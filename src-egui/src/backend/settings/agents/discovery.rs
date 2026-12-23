//! Backend Test and Refresh models (Settings › Models and providers),
//! including `apply_discovered_models`.
//!
//! HTTP providers (Ollama, custom Anthropic gateways, OpenAI and
//! OpenAI-compatible endpoints) are queried with `reqwest`; the CLI
//! providers go through their own probes (`codex
//! login status` / `codex debug models`, the Codex app-server in probe
//! mode, `agy models` and an Antigravity / custom ACP probe session).
//!
//! The API key is passed in by the caller (the keychain lookup lives in
//! [`super::net`]), so tests drive every HTTP path against a local fake
//! server without touching secure storage.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use claudette::agent::{
    AcpDialect, AcpSession, AcpSessionOptions, AntigravityAcpOptions, AntigravityAcpSession,
    CodexAppServerOptions, CodexAppServerSession, apply_antigravity_acp_env,
    parse_agy_model_listing, resolve_agy_path, resolve_codex_path, stop_agent_graceful,
};
use claudette::agent_backend::{
    AgentBackendApiProtocol, AgentBackendConfig, AgentBackendKind, AgentBackendModel,
};
use serde_json::Value;

use super::backends::is_official_openai_base;

/// `api_protocol::PROBE_TIMEOUT`.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// A bound on discovery requests so a dead endpoint can't hang the card.
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// `BackendStatus` (minus the reloaded list, which the caller attaches).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub ok: bool,
    pub message: String,
}

impl Status {
    fn new(ok: bool, message: impl Into<String>) -> Self {
        Self {
            ok,
            message: message.into(),
        }
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .build()
        .unwrap_or_default()
}

/// `discover_models`.
pub async fn discover_models(
    backend: &AgentBackendConfig,
    secret: Option<&str>,
) -> Result<Vec<AgentBackendModel>, String> {
    match backend.kind {
        AgentBackendKind::Ollama => {
            let base = backend
                .base_url
                .as_deref()
                .unwrap_or("http://localhost:11434")
                .trim_end_matches('/');
            let value = client()
                .get(format!("{base}/api/tags"))
                .send()
                .await
                .map_err(|e| format!("Failed to query Ollama: {e}"))?
                .error_for_status()
                .map_err(|e| format!("Ollama model discovery failed: {e}"))?
                .json::<Value>()
                .await
                .map_err(|e| format!("Invalid Ollama model response: {e}"))?;
            Ok(models_from_ollama_tags(
                &value,
                backend.context_window_default,
            ))
        }
        AgentBackendKind::CustomAnthropic => {
            let base = backend
                .base_url
                .as_deref()
                .ok_or("Custom Anthropic backend needs a base URL")?
                .trim_end_matches('/');
            let mut request = client().get(format!("{base}/v1/models"));
            if let Some(secret) = secret {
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
        AgentBackendKind::OpenAiApi => discover_openai_api_models(backend, secret).await,
        AgentBackendKind::CodexSubscription => discover_codex_models().await,
        AgentBackendKind::CodexNative => discover_codex_native_models(backend).await,
        AgentBackendKind::Antigravity => discover_antigravity_models(backend).await,
        AgentBackendKind::CustomAcp => discover_custom_acp_models(backend).await,
        _ => Ok(backend.manual_models.clone()),
    }
}

/// `test_backend_connectivity`.
pub async fn test_connectivity(
    backend: &AgentBackendConfig,
    secret: Option<&str>,
) -> Result<Status, String> {
    match backend.kind {
        AgentBackendKind::Anthropic => Ok(Status::new(
            true,
            "Using Claude Code's default authentication",
        )),
        AgentBackendKind::CodexSubscription => {
            let status = codex_login_status().await?;
            let models = discover_codex_models().await.unwrap_or_default();
            Ok(Status::new(
                true,
                format!("{status}. Found {} model(s).", models.len()),
            ))
        }
        AgentBackendKind::CodexNative => test_codex_native_connectivity(backend).await,
        AgentBackendKind::Antigravity => test_antigravity_connectivity(backend).await,
        AgentBackendKind::CustomAcp => test_custom_acp_connectivity(backend).await,
        AgentBackendKind::OpenAiApi => {
            discover_openai_api_models(backend, secret)
                .await
                .map(|models| {
                    Status::new(
                        true,
                        format!("API key works. Found {} model(s).", models.len()),
                    )
                })
        }
        _ => discover_models(backend, secret).await.map(|models| {
            Status::new(true, format!("Connected. Found {} model(s).", models.len()))
        }),
    }
}

async fn discover_openai_api_models(
    backend: &AgentBackendConfig,
    secret: Option<&str>,
) -> Result<Vec<AgentBackendModel>, String> {
    let secret = secret.ok_or("OpenAI API backend requires an API key in Settings -> Models")?;
    let base = backend
        .base_url
        .as_deref()
        .unwrap_or("https://api.openai.com")
        .trim_end_matches('/');
    let value = client()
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

/// Ollama's `/api/tags` (`model`, else `name`).
pub fn models_from_ollama_tags(value: &Value, default_context: u32) -> Vec<AgentBackendModel> {
    value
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
                context_window_tokens: default_context,
                discovered: true,
            })
        })
        .collect()
}

/// `models_from_openai_shape`.
pub fn models_from_openai_shape(value: &Value, default_context: u32) -> Vec<AgentBackendModel> {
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
            })
        })
        .collect()
}

/// OpenRouter `context_length`, Groq `context_window`, vLLM `max_model_len`.
fn reported_context_window(model: &Value) -> Option<u32> {
    ["context_length", "context_window", "max_model_len"]
        .iter()
        .find_map(|key| model.get(key).and_then(Value::as_u64))
        .and_then(|tokens| u32::try_from(tokens).ok())
        .filter(|tokens| *tokens > 0)
}

/// `openai_api_url`.
pub fn openai_api_url(base: &str, path: &str) -> String {
    let base = base.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/{path}")
    } else {
        format!("{base}/v1/{path}")
    }
}

/// `filter_openai_models`.
pub fn filter_openai_models(
    models: Vec<AgentBackendModel>,
    official_openai: bool,
) -> Vec<AgentBackendModel> {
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

fn is_openai_text_model(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    const EXCLUDED: [&str; 11] = [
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
    if EXCLUDED.iter().any(|needle| id.contains(needle)) {
        return false;
    }
    ["gpt-", "o1", "o3", "o4", "codex"]
        .iter()
        .any(|p| id.starts_with(p))
}

fn is_compatible_endpoint_chat_model(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    const EXCLUDED: [&str; 11] = [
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
    !EXCLUDED.iter().any(|needle| id.contains(needle))
}

/// `config::discovery_replaces_manual_models`.
fn discovery_replaces_manual_models(kind: AgentBackendKind) -> bool {
    matches!(
        kind,
        AgentBackendKind::Ollama
            | AgentBackendKind::CodexSubscription
            | AgentBackendKind::CodexNative
            | AgentBackendKind::Antigravity
    )
}

/// `config::apply_discovered_models`.
pub fn apply_discovered_models(
    backend: &mut AgentBackendConfig,
    discovered: Vec<AgentBackendModel>,
) {
    if !discovered.is_empty() {
        if discovery_replaces_manual_models(backend.kind) {
            backend.manual_models.clear();
        } else if backend.kind == AgentBackendKind::OpenAiApi {
            backend
                .manual_models
                .retain(|manual| !discovered.iter().any(|found| found.id == manual.id));
        }
    }
    if !discovered.is_empty()
        && !backend.default_model.as_deref().is_some_and(|model| {
            discovered.iter().any(|found| found.id == model)
                || backend.manual_models.iter().any(|m| m.id == model)
        })
    {
        backend.default_model = discovered
            .iter()
            .find(|model| !backend.hidden_models.contains(&model.id))
            .or_else(|| discovered.first())
            .map(|model| model.id.clone());
    }
    backend.discovered_models = discovered;
}

// ---- API protocol detection (`api_protocol.rs`) ----

/// `detects_api_protocol`.
pub fn detects_api_protocol(backend: &AgentBackendConfig) -> bool {
    backend.kind == AgentBackendKind::OpenAiApi
        && !is_official_openai_base(backend.base_url.as_deref())
}

/// `anthropic_base_root`.
pub fn anthropic_base_root(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    base.strip_suffix("/v1").unwrap_or(base).to_string()
}

/// `is_anthropic_messages_reply`.
pub fn is_anthropic_messages_reply(status: u16, body: &str) -> bool {
    if matches!(status, 404 | 405) {
        return false;
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_owned))
        .is_some_and(|kind| kind == "error" || kind == "message")
}

/// `probe_rejected_key`.
pub fn probe_rejected_key(status: u16, body: &str) -> bool {
    if !matches!(status, 401 | 403) {
        return false;
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .filter(|v| v.get("type").and_then(Value::as_str) == Some("error"))
        .and_then(|v| {
            v.pointer("/error/type")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .is_some_and(|kind| kind == "authentication_error" || kind == "permission_error")
}

/// `probe_api_protocol`: `(protocol, key_rejected)`, `None` when the probe
/// could not complete. The empty body cannot start a billed generation.
async fn probe_api_protocol(
    base_url: &str,
    secret: &str,
) -> Option<(AgentBackendApiProtocol, bool)> {
    let client = reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .build()
        .ok()?;
    let response = client
        .post(format!("{}/v1/messages", anthropic_base_root(base_url)))
        .header("x-api-key", secret)
        .bearer_auth(secret)
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({}))
        .send()
        .await
        .ok()?;
    let status = response.status().as_u16();
    let body = response.text().await.ok()?;
    let protocol = if is_anthropic_messages_reply(status, &body) {
        AgentBackendApiProtocol::AnthropicMessages
    } else {
        AgentBackendApiProtocol::OpenAiResponses
    };
    Some((protocol, probe_rejected_key(status, &body)))
}

/// `refresh_detected_api_protocol`: true when the endpoint refused the key.
pub async fn refresh_detected_api_protocol(
    backend: &mut AgentBackendConfig,
    secret: Option<&str>,
) -> bool {
    if !detects_api_protocol(backend) {
        backend.detected_api_protocol = None;
        return false;
    }
    let (Some(base_url), Some(secret)) = (backend.base_url.clone(), secret) else {
        return false;
    };
    match probe_api_protocol(&base_url, secret).await {
        Some((protocol, rejected)) => {
            backend.detected_api_protocol = Some(protocol);
            rejected
        }
        None => false,
    }
}

// ---- CLI providers ----

fn codex_cli_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let mut command = claudette::process::command(program);
    claudette::process::sanitize_codex_subprocess_env(&mut command);
    command.env("PATH", claudette::env::enriched_path());
    command
}

/// `agy_cli_command`.
pub fn agy_cli_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let mut command = claudette::process::command(program);
    command.env("PATH", claudette::env::enriched_path());
    apply_antigravity_acp_env(
        &mut command,
        claudette::agent::antigravity_acp::agy_uses_api_key(dirs::home_dir().as_deref()),
    );
    command
}

/// `codex login` (or any other `codex` subcommand) with the desktop app's
/// environment hygiene.
pub async fn codex_command() -> tokio::process::Command {
    codex_cli_command(resolve_codex_path().await)
}

/// `codex_login_status`.
pub async fn codex_login_status() -> Result<String, String> {
    let output = codex_command()
        .await
        .kill_on_drop(true)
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
    Ok(if stdout.is_empty() {
        "Codex authenticated".to_string()
    } else {
        stdout
    })
}

/// `discover_codex_models` (`codex debug models`).
pub async fn discover_codex_models() -> Result<Vec<AgentBackendModel>, String> {
    codex_login_status().await?;
    let output = codex_command()
        .await
        .kill_on_drop(true)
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

/// `codex_models_from_debug_catalog`.
pub fn codex_models_from_debug_catalog(value: &Value) -> Result<Vec<AgentBackendModel>, String> {
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .ok_or("Codex model catalog did not include `models`")?;
    Ok(models
        .iter()
        .filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter_map(|m| {
            let id = m.get("slug").and_then(Value::as_str)?;
            let label = m.get("display_name").and_then(Value::as_str).unwrap_or(id);
            let context = m
                .get("context_window")
                .or_else(|| m.get("max_context_window"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(272_000);
            Some(AgentBackendModel {
                id: id.to_string(),
                label: label.to_string(),
                context_window_tokens: context,
                discovered: true,
            })
        })
        .collect())
}

fn probe_cwd() -> std::path::PathBuf {
    std::env::current_dir()
        .ok()
        .filter(|p| p.exists())
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
}

async fn start_codex_native_control_session() -> Result<CodexAppServerSession, String> {
    CodexAppServerSession::start_with_options(
        &probe_cwd(),
        env!("CARGO_PKG_VERSION"),
        CodexAppServerOptions {
            probe_mode: true,
            ..Default::default()
        },
    )
    .await
}

fn ensure_codex_native_authenticated(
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

/// `codex_native_models_from_app_server`.
pub fn codex_native_models_from_app_server(
    backend: &AgentBackendConfig,
    models: Vec<claudette::agent::codex_app_server::CodexAppServerModel>,
    catalog_models: &[AgentBackendModel],
) -> Vec<AgentBackendModel> {
    let mut seen = HashSet::new();
    let context_by_id: HashMap<&str, u32> = catalog_models
        .iter()
        .map(|m| (m.id.as_str(), m.context_window_tokens))
        .collect();
    let mut converted: Vec<_> = models
        .into_iter()
        .filter(|m| !m.hidden)
        .filter(|m| seen.insert(m.id.clone()))
        .map(|m| {
            let context_window_tokens = context_by_id
                .get(m.id.as_str())
                .copied()
                .unwrap_or(backend.context_window_default);
            (
                AgentBackendModel {
                    id: m.id,
                    label: m.label,
                    context_window_tokens,
                    discovered: true,
                },
                m.is_default,
            )
        })
        .collect();
    let rank = |id: &str, is_default: bool| -> u8 {
        u8::from(!(backend.default_model.as_deref() == Some(id) || is_default))
    };
    converted.sort_by(|a, b| {
        rank(&a.0.id, a.1)
            .cmp(&rank(&b.0.id, b.1))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    converted.into_iter().map(|(m, _)| m).collect()
}

async fn discover_codex_native_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let session = start_codex_native_control_session().await?;
    let pid = session.pid();
    let result = async {
        let account = session.read_account(false).await?;
        ensure_codex_native_authenticated(&account)?;
        let catalog = discover_codex_models().await.unwrap_or_default();
        Ok(codex_native_models_from_app_server(
            backend,
            session.list_models().await?,
            &catalog,
        ))
    }
    .await;
    let _ = stop_agent_graceful(pid).await;
    result
}

async fn test_codex_native_connectivity(backend: &AgentBackendConfig) -> Result<Status, String> {
    let session = start_codex_native_control_session().await?;
    let pid = session.pid();
    let result = async {
        let account = session.read_account(true).await?;
        ensure_codex_native_authenticated(&account)?;
        let catalog = discover_codex_models().await.unwrap_or_default();
        let models =
            codex_native_models_from_app_server(backend, session.list_models().await?, &catalog);
        let label = account
            .email
            .as_deref()
            .or(account.account_type.as_deref())
            .unwrap_or("Codex");
        Ok(Status::new(
            true,
            format!(
                "Codex app-server authenticated as {label}. Found {} model(s).",
                models.len()
            ),
        ))
    }
    .await;
    let _ = stop_agent_graceful(pid).await;
    result
}

/// `discover_antigravity_models` (`agy models`).
pub(super) async fn discover_antigravity_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let output = agy_cli_command(resolve_agy_path().await)
        .kill_on_drop(true)
        .arg("models")
        .output()
        .await
        .map_err(|e| {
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
    let mut models = parse_agy_model_listing(&String::from_utf8_lossy(&output.stdout));
    if backend.context_window_default > 0 {
        for m in &mut models {
            if m.context_window_tokens == 0 {
                m.context_window_tokens = backend.context_window_default;
            }
        }
    }
    if models.is_empty() {
        return Err("`agy models` returned no models".to_string());
    }
    Ok(models)
}

async fn test_antigravity_connectivity(backend: &AgentBackendConfig) -> Result<Status, String> {
    let session = AntigravityAcpSession::start_with_options(
        &probe_cwd(),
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
        Ok(Status::new(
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

/// `custom_acp_probe_options`.
pub fn custom_acp_probe_options(backend: &AgentBackendConfig) -> Result<AcpSessionOptions, String> {
    let command = backend
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("ACP backend `{}` requires a command", backend.label))?;
    Ok(AcpSessionOptions {
        program: Some(std::path::PathBuf::from(command)),
        args: backend.args.clone(),
        dialect: AcpDialect::Generic,
        agent_label: Some(backend.label.clone()),
        harness_name: Some("acp".to_string()),
        probe_mode: true,
        ..Default::default()
    })
}

fn acp_default_ctx(backend: &AgentBackendConfig) -> u32 {
    if backend.context_window_default > 0 {
        backend.context_window_default
    } else {
        200_000
    }
}

async fn discover_custom_acp_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let options = custom_acp_probe_options(backend)?;
    let session =
        AcpSession::start_with_options(&probe_cwd(), env!("CARGO_PKG_VERSION"), options).await?;
    let pid = session.pid();
    let result = session.discover_models(acp_default_ctx(backend)).await;
    let _ = stop_agent_graceful(pid).await;
    match result {
        Ok(models) if !models.is_empty() => Ok(models),
        Ok(_) => Ok(backend.manual_models.clone()),
        Err(_) if !backend.manual_models.is_empty() => Ok(backend.manual_models.clone()),
        Err(err) => Err(err),
    }
}

async fn test_custom_acp_connectivity(backend: &AgentBackendConfig) -> Result<Status, String> {
    let options = custom_acp_probe_options(backend)?;
    let session =
        AcpSession::start_with_options(&probe_cwd(), env!("CARGO_PKG_VERSION"), options).await?;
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
    let models = session
        .discover_models(acp_default_ctx(backend))
        .await
        .unwrap_or_default();
    let _ = stop_agent_graceful(pid).await;
    let note = if models.is_empty() {
        String::new()
    } else {
        format!(" Found {} model(s).", models.len())
    };
    Ok(Status::new(
        true,
        format!("{name}{version} ACP connected.{note}"),
    ))
}
