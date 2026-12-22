//! Facade for the per-backend agent-runtime layer. The 9 Tauri commands
//! that the frontend invokes (and the two `resolve_backend_*` helpers
//! that `chat::send` calls) live here; everything else has been peeled
//! into focused submodules. See each `mod` declaration's owning file
//! for the relevant cluster.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use claudette::agent::{resolve_agy_path, resolve_codex_path};
use claudette::agent_backend::{AgentBackendConfig, AgentBackendRuntimeHarness};
use claudette::db::Database;
use claudette::env_provider::ResolvedEnv;
use claudette::plugin::{delete_secure_secret, load_secure_secret, save_secure_secret};
use claudette::plugin_runtime::host_api::WorkspaceInfo;

use crate::state::AppState;

const CODEX_LOGIN_COMPLETE_EVENT: &str = "codex://login-complete";
const ANTIGRAVITY_LOGIN_COMPLETE_EVENT: &str = "antigravity://login-complete";

#[derive(Clone, Serialize)]
struct CodexLoginComplete {
    success: bool,
    error: Option<String>,
}

mod antigravity_gate;
mod api_protocol;
mod auto_detect;
mod codex_auth;
mod codex_gate;
mod config;
mod discovery;
mod endpoint_label;
mod gateway;
mod gateway_translate;
mod harness;
mod review_check;
mod runtime_dispatch;

pub use gateway::BackendGateway;
pub use harness::agent_harness;
pub(crate) use harness::{agent_identity, lacks_slash_commands};
pub use review_check::review_model_issue;
pub use runtime_dispatch::{
    backend_kind_for_id, resolve_backend_request_defaults, resolve_backend_runtime,
    resolve_naming_target,
};

use antigravity_gate::{apply_detected_first_class_gates, resolve_gated_backend_list_default};
use auto_detect::{
    apply_backend_auto_detections, persist_backend_auto_detect_opt_out, probe_antigravity_backend,
    probe_codex_backend, probe_model_discovery_backend, should_probe_backend_auto_detection,
    skipped_backend_auto_detection,
};
use codex_gate::{
    NATIVE_CODEX_BACKEND_ID, ensure_backend_allowed_by_gate, ensure_backend_id_allowed_by_gate,
    ensure_native_codex_enabled,
};
pub use config::{BackendListResponse, BackendSecretUpdate, BackendStatus};
use config::{
    SECRET_BUCKET, apply_discovered_models, find_backend, load_backend_configs,
    load_backend_configs_tolerant, normalize_backend, purge_retired_backend_settings,
    save_backend_configs,
};
use discovery::{agy_cli_command, codex_cli_command, discover_models, test_backend_connectivity};

/// Read the stored secret (typically an API key / bearer token) for a
/// configured agent backend. Returns `Ok(None)` when nothing is stored
/// for that backend id. Exposed as a small public surface so sibling
/// command modules (`commands::usage`) can resolve a backend's secret
/// without needing visibility into the `agent_backends::config` bucket
/// constant or the keychain plumbing in `claudette::plugin`.
pub fn load_backend_secret(backend_id: &str) -> Result<Option<String>, String> {
    load_secure_secret(SECRET_BUCKET, backend_id)
}

#[tauri::command]
pub async fn list_agent_backends(
    state: State<'_, AppState>,
) -> Result<BackendListResponse, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    purge_retired_backend_settings(&db)?;
    let stored_default = db
        .get_app_setting("default_agent_backend")
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| "anthropic".to_string());
    let mut loaded = load_backend_configs_tolerant(&db)?;
    let default_backend_id = resolve_gated_backend_list_default(
        &db,
        &loaded.backends,
        &mut loaded.warnings,
        stored_default,
    )?;
    Ok(BackendListResponse {
        backends: loaded.backends,
        default_backend_id,
        warnings: loaded.warnings,
    })
}

#[tauri::command]
pub async fn auto_detect_agent_backends(
    state: State<'_, AppState>,
) -> Result<BackendListResponse, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let mut backends = load_backend_configs(&db)?;
    let codex = backends
        .iter()
        .find(|backend| backend.id == NATIVE_CODEX_BACKEND_ID)
        .cloned();
    let ollama = backends
        .iter()
        .find(|backend| backend.id == "ollama")
        .cloned();
    let antigravity = backends
        .iter()
        .find(|backend| backend.id == "antigravity")
        .cloned();
    let probe_codex = should_probe_backend_auto_detection(&db, NATIVE_CODEX_BACKEND_ID)?;
    let probe_ollama = should_probe_backend_auto_detection(&db, "ollama")?;
    let probe_antigravity = should_probe_backend_auto_detection(&db, "antigravity")?;

    let (codex_detection, ollama_detection, antigravity_detection) = tokio::join!(
        async move {
            if probe_codex {
                probe_codex_backend(codex).await
            } else {
                skipped_backend_auto_detection(NATIVE_CODEX_BACKEND_ID)
            }
        },
        async move {
            if probe_ollama {
                probe_model_discovery_backend(ollama).await
            } else {
                skipped_backend_auto_detection("ollama")
            }
        },
        async move {
            if probe_antigravity {
                probe_antigravity_backend(antigravity).await
            } else {
                skipped_backend_auto_detection("antigravity")
            }
        },
    );
    let mut detections = vec![codex_detection, ollama_detection, antigravity_detection];
    if apply_detected_first_class_gates(&db, &detections)? {
        backends = load_backend_configs(&db)?;
    }
    let (changed, mut warnings) = apply_backend_auto_detections(&db, &mut backends, &detections)?;
    warnings.extend(
        detections
            .drain(..)
            .filter_map(|detection| detection.warning),
    );
    if changed {
        save_backend_configs(&db, &backends)?;
    }
    let mut loaded = load_backend_configs_tolerant(&db)?;
    loaded.warnings.extend(warnings);

    let stored_default = db
        .get_app_setting("default_agent_backend")
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| "anthropic".to_string());
    let default_backend_id = resolve_gated_backend_list_default(
        &db,
        &loaded.backends,
        &mut loaded.warnings,
        stored_default,
    )?;

    Ok(BackendListResponse {
        backends: loaded.backends,
        default_backend_id,
        warnings: loaded.warnings,
    })
}

#[tauri::command]
pub async fn save_agent_backend(
    backend: AgentBackendConfig,
    state: State<'_, AppState>,
) -> Result<Vec<AgentBackendConfig>, String> {
    if backend.id == "anthropic" {
        return Err("The built-in Claude Code backend cannot be overwritten".to_string());
    }
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let mut backend = normalize_backend(backend);
    ensure_backend_allowed_by_gate(&db, &backend)?;
    persist_backend_auto_detect_opt_out(&db, &backend)?;
    let mut backends = load_backend_configs(&db)?;
    api_protocol::carry_detected_api_protocol(
        backends.iter().find(|b| b.id == backend.id),
        &mut backend,
    );
    endpoint_label::follow_base_url(backends.iter().find(|b| b.id == backend.id), &mut backend);
    if let Some(existing) = backends.iter_mut().find(|b| b.id == backend.id) {
        *existing = backend;
    } else {
        backends.push(backend);
    }
    save_backend_configs(&db, &backends)?;
    load_backend_configs(&db)
}

/// Persist the user's per-backend runtime override.
///
/// `harness` is `None` to clear the override (the resolver falls back
/// to `AgentBackendKind::default_harness`). A `Some` value must be in
/// the kind's `available_harnesses` list — otherwise the call is
/// rejected so a malicious frontend cannot bypass the per-kind matrix.
/// The built-in Anthropic backend always rejects overrides because its
/// kind only permits the Claude CLI harness.
#[tauri::command]
pub async fn set_agent_backend_runtime_harness(
    backend_id: String,
    harness: Option<AgentBackendRuntimeHarness>,
    state: State<'_, AppState>,
) -> Result<Vec<AgentBackendConfig>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    ensure_backend_id_allowed_by_gate(&db, &backend_id)?;
    let mut backends = load_backend_configs(&db)?;
    let slot = backends
        .iter_mut()
        .find(|backend| backend.id == backend_id)
        .ok_or_else(|| format!("Unknown backend `{backend_id}`"))?;
    if let Some(harness) = harness {
        if !slot.kind.available_harnesses().contains(&harness) {
            return Err(format!(
                "Backend `{}` ({:?}) does not allow harness `{:?}`",
                slot.id, slot.kind, harness
            ));
        }
        slot.runtime_harness = Some(harness);
    } else {
        slot.runtime_harness = None;
    }
    save_backend_configs(&db, &backends)?;
    load_backend_configs(&db)
}

#[tauri::command]
pub async fn delete_agent_backend(
    backend_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<AgentBackendConfig>, String> {
    if matches!(
        backend_id.as_str(),
        "anthropic"
            | "ollama"
            | "openai-api"
            | "codex-subscription"
            | "codex"
            | "experimental-codex"
            | "antigravity"
    ) {
        return Err("Built-in backends can be disabled but not deleted".to_string());
    }
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let mut backends = load_backend_configs(&db)?;
    backends.retain(|backend| backend.id != backend_id);
    save_backend_configs(&db, &backends)?;
    let _ = db.delete_app_setting(&claudette::agent::workspace_naming_model_setting_key(
        &backend_id,
    ));
    let _ = delete_secure_secret(SECRET_BUCKET, &backend_id);
    load_backend_configs(&db)
}

#[tauri::command]
pub async fn save_agent_backend_secret(update: BackendSecretUpdate) -> Result<(), String> {
    match update.value {
        Some(value) if !value.is_empty() => {
            save_secure_secret(SECRET_BUCKET, &update.backend_id, &value)
        }
        _ => delete_secure_secret(SECRET_BUCKET, &update.backend_id),
    }
}

#[tauri::command]
pub async fn refresh_agent_backend_models(
    backend_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<AgentBackendConfig>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    ensure_backend_id_allowed_by_gate(&db, &backend_id)?;
    let mut backends = load_backend_configs(&db)?;
    let idx = backends
        .iter()
        .position(|backend| backend.id == backend_id)
        .ok_or_else(|| format!("Unknown backend `{backend_id}`"))?;
    ensure_backend_allowed_by_gate(&db, &backends[idx])?;
    let discovered = discover_models(&backends[idx]).await?;
    apply_discovered_models(&mut backends[idx], discovered);
    api_protocol::refresh_detected_api_protocol(&mut backends[idx]).await;
    save_backend_configs(&db, &backends)?;
    load_backend_configs(&db)
}

#[tauri::command]
pub async fn test_agent_backend(
    backend_id: String,
    state: State<'_, AppState>,
) -> Result<BackendStatus, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    ensure_backend_id_allowed_by_gate(&db, &backend_id)?;
    let backend = find_backend(&db, Some(&backend_id))?;
    ensure_backend_allowed_by_gate(&db, &backend)?;
    let mut status = test_backend_connectivity(&backend).await?;
    if status.ok && backend.model_discovery {
        let mut backends = load_backend_configs(&db)?;
        if let Some(idx) = backends.iter().position(|item| item.id == backend_id) {
            let discovered = discover_models(&backends[idx]).await?;
            apply_discovered_models(&mut backends[idx], discovered);
            if api_protocol::refresh_detected_api_protocol(&mut backends[idx]).await {
                // Listing models is often public, so it proves nothing
                // about the key; the endpoint's own refusal does.
                status.ok = false;
                status.message = format!(
                    "{} rejected the API key. Check the key and test again.",
                    backends[idx].label
                );
            }
            save_backend_configs(&db, &backends)?;
            status.backends = Some(load_backend_configs(&db)?);
        }
    }
    Ok(status)
}

#[tauri::command]
pub async fn launch_codex_login(
    workspace_id: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    ensure_native_codex_enabled(&db)?;
    drop(db);

    let codex_path = resolve_codex_path().await;
    let workspace_env = resolve_codex_login_workspace_env(&state, workspace_id.as_deref()).await?;
    let mut command = build_codex_login_command(codex_path.as_os_str(), workspace_env.as_ref());
    let mut child = command
        .spawn()
        .map_err(|e| format!("Failed to launch `codex login`: {e}"))?;
    // After `codex login` exits successfully, drop every persistent
    // Codex app-server session held in AppState. The browser flow
    // rotates the refresh token on disk, but any codex-app-server
    // subprocess we already spawned still holds the old credentials
    // in memory and would 401 on every subsequent `turn/start`. Setting
    // `persistent_session = None` makes the next `send_chat_message`
    // respawn a fresh subprocess that picks up the new tokens.
    //
    // Dropping the `Arc<AgentSession>` is *not* enough on its own —
    // the session's stdout/stderr reader and exit-watcher tasks own
    // their own handles to `tokio::process::Child` and stdio, so they
    // outlive the Arc and keep the subprocess alive. The pattern
    // established in `chat/send.rs` (MCP-config teardown ~L1253, plan
    // mode ~L1510, env-drift ~L1658) is: capture PIDs under the lock,
    // null out `persistent_session` + `active_pid`, *release the
    // lock*, then call `agent::stop_agent_graceful(pid)` for each.
    // Mirror that here so we don't orphan a doomed app-server that
    // keeps retrying its 401s, holding fds and a thread pool worker
    // until Claudette quits.
    //
    // Non-zero exits (user cancelled the browser flow, etc.) leave
    // existing sessions alone — the user can retry without losing
    // their working session.
    tokio::spawn(async move {
        let status = child.wait().await;
        let success = match status.as_ref() {
            Ok(s) if s.success() => true,
            Ok(s) => {
                // User cancelled the browser flow or `codex login`
                // exited non-zero for any other reason — leave
                // existing sessions alone, but record the exit so
                // anyone debugging "why didn't /login take effect?"
                // can correlate.
                tracing::info!(
                    target: "claudette::agent",
                    code = ?s.code(),
                    "`codex login` exited non-zero; skipping Codex session sweep"
                );
                let _ = app.emit(
                    CODEX_LOGIN_COMPLETE_EVENT,
                    CodexLoginComplete {
                        success: false,
                        error: Some(format!("`codex login` exited with {s}")),
                    },
                );
                false
            }
            Err(err) => {
                // wait() failure is rare (e.g. the Child handle was
                // taken or the process was reaped under us) but it
                // surfaces here as the *same* silent skip path as a
                // user-cancel. Logging keeps the failure mode visible
                // — without this, the sweep gets quietly bypassed
                // and the user re-types /login wondering what changed.
                tracing::warn!(
                    target: "claudette::agent",
                    error = %err,
                    "failed to wait for `codex login` child; skipping Codex session sweep"
                );
                let _ = app.emit(
                    CODEX_LOGIN_COMPLETE_EVENT,
                    CodexLoginComplete {
                        success: false,
                        error: Some(format!("Failed to wait on `codex login`: {err}")),
                    },
                );
                false
            }
        };
        if !success {
            return;
        }
        let state = app.state::<AppState>();
        let stale_pids: Vec<(String, u32)> = {
            let mut agents = state.agents.write().await;
            let mut collected = Vec::new();
            for (chat_session_id, session_state) in agents.iter_mut() {
                let codex_pid = session_state.persistent_session.as_ref().and_then(|s| {
                    (s.kind() == claudette::agent::AgentHarnessKind::CodexAppServer)
                        .then(|| s.pid())
                });
                if let Some(pid) = codex_pid {
                    tracing::info!(
                        target: "claudette::agent",
                        chat_session_id = %chat_session_id,
                        pid,
                        "dropping Codex persistent session after successful `codex login` so next turn picks up fresh tokens"
                    );
                    session_state.persistent_session = None;
                    session_state.active_pid = None;
                    collected.push((chat_session_id.clone(), pid));
                }
            }
            collected
        };
        // Lock released — now kill the orphaned subprocesses.
        for (chat_session_id, pid) in stale_pids {
            if let Err(err) = claudette::agent::stop_agent_graceful(pid).await {
                tracing::warn!(
                    target: "claudette::agent",
                    chat_session_id = %chat_session_id,
                    pid,
                    error = %err,
                    "failed to stop stale codex-app-server after `codex login`"
                );
            }
        }
        let _ = app.emit(
            CODEX_LOGIN_COMPLETE_EVENT,
            CodexLoginComplete {
                success: true,
                error: None,
            },
        );
    });
    Ok(())
}

#[tauri::command]
pub async fn launch_antigravity_login(
    workspace_id: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let agy_path = resolve_agy_path().await;
    let workspace_env = resolve_codex_login_workspace_env(&state, workspace_id.as_deref()).await?;
    let mut command = agy_cli_command(agy_path);
    command.args(["acp", "--login"]);
    apply_resolved_env_to_codex_login(&mut command, workspace_env.as_ref());
    let mut child = command.spawn().map_err(|e| {
        claudette::missing_cli::map_spawn_err(&e, "agy", || {
            format!("Failed to launch `agy acp --login`: {e}")
        })
    })?;

    tokio::spawn(async move {
        let status = child.wait().await;
        let success = match status.as_ref() {
            Ok(s) if s.success() => true,
            Ok(s) => {
                tracing::info!(
                    target: "claudette::agent",
                    code = ?s.code(),
                    "`agy acp --login` exited non-zero; skipping Antigravity session sweep"
                );
                let _ = app.emit(
                    ANTIGRAVITY_LOGIN_COMPLETE_EVENT,
                    CodexLoginComplete {
                        success: false,
                        error: Some(format!("`agy acp --login` exited with {s}")),
                    },
                );
                false
            }
            Err(err) => {
                tracing::warn!(
                    target: "claudette::agent",
                    error = %err,
                    "failed to wait for `agy acp --login` child; skipping Antigravity session sweep"
                );
                let _ = app.emit(
                    ANTIGRAVITY_LOGIN_COMPLETE_EVENT,
                    CodexLoginComplete {
                        success: false,
                        error: Some(format!("Failed to wait on `agy acp --login`: {err}")),
                    },
                );
                false
            }
        };
        if !success {
            return;
        }
        claudette::usage::antigravity_account::clear_sign_in_hold();
        let state = app.state::<AppState>();
        *state.antigravity_usage_cache.write().await = None;
        let stale_pids: Vec<(String, u32)> = {
            let mut agents = state.agents.write().await;
            let mut collected = Vec::new();
            for (chat_session_id, session_state) in agents.iter_mut() {
                let agy_pid = session_state.persistent_session.as_ref().and_then(|s| {
                    (s.kind() == claudette::agent::AgentHarnessKind::AntigravityAcp)
                        .then(|| s.pid())
                });
                if let Some(pid) = agy_pid {
                    tracing::info!(
                        target: "claudette::agent",
                        chat_session_id = %chat_session_id,
                        pid,
                        "dropping Antigravity persistent session after successful `agy acp --login`"
                    );
                    session_state.persistent_session = None;
                    session_state.active_pid = None;
                    collected.push((chat_session_id.clone(), pid));
                }
            }
            collected
        };
        for (chat_session_id, pid) in stale_pids {
            if let Err(err) = claudette::agent::stop_agent_graceful(pid).await {
                tracing::warn!(
                    target: "claudette::agent",
                    chat_session_id = %chat_session_id,
                    pid,
                    error = %err,
                    "failed to stop stale agy acp process after login"
                );
            }
        }
        let _ = app.emit(
            ANTIGRAVITY_LOGIN_COMPLETE_EVENT,
            CodexLoginComplete {
                success: true,
                error: None,
            },
        );
    });
    Ok(())
}

struct CodexLoginWorkspaceEnv {
    worktree: PathBuf,
    resolved: ResolvedEnv,
}

async fn resolve_codex_login_workspace_env(
    state: &AppState,
    workspace_id: Option<&str>,
) -> Result<Option<CodexLoginWorkspaceEnv>, String> {
    let Some(workspace_id) = workspace_id else {
        return Ok(None);
    };
    let (worktree, ws_info, disabled) = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        let workspace = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|workspace| workspace.id == workspace_id)
            .ok_or("Workspace not found")?;
        let Some(worktree) = codex_login_worktree_path(&workspace) else {
            return Ok(None);
        };
        let repo = db
            .get_repository(&workspace.repository_id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        let repo_id = workspace.repository_id.clone();
        let disabled = crate::commands::env::load_disabled_providers(&db, &repo_id);
        let code_trust = claudette::code_trust::for_workspace(&db, &workspace.id);
        let ws_info = WorkspaceInfo {
            id: workspace.id,
            name: workspace.name,
            branch: workspace.branch_name,
            worktree_path: worktree.to_string_lossy().into_owned(),
            repo_path: repo.path,
            repo_id: Some(repo_id.clone()),
            code_trust: Some(code_trust),
        };
        (worktree, ws_info, disabled)
    };

    let registry = state.plugins_snapshot().await;
    let resolved = claudette::env_provider::resolve_with_registry_streaming(
        &registry,
        &state.env_cache,
        &worktree,
        &ws_info,
        &disabled,
        None,
        None,
    )
    .await;
    Ok(Some(CodexLoginWorkspaceEnv { worktree, resolved }))
}

fn codex_login_worktree_path(workspace: &claudette::model::Workspace) -> Option<PathBuf> {
    workspace.worktree_path.as_deref().map(PathBuf::from)
}

fn build_codex_login_command(
    codex_path: &OsStr,
    workspace_env: Option<&CodexLoginWorkspaceEnv>,
) -> tokio::process::Command {
    let login_arg = "login".to_string();
    if let Some(ctx) = workspace_env
        && let Some(argv) = claudette::env_provider::nix_develop_command_wrap(
            &ctx.worktree,
            &ctx.resolved,
            codex_path,
            std::slice::from_ref(&login_arg),
        )
    {
        return codex_login_command_from_argv(argv, Some(&ctx.worktree));
    }

    let mut command = codex_cli_command(codex_path);
    command.arg(login_arg);
    apply_resolved_env_to_codex_login(&mut command, workspace_env);
    command
}

fn codex_login_command_from_argv(
    argv: Vec<OsString>,
    worktree: Option<&Path>,
) -> tokio::process::Command {
    let mut iter = argv.into_iter();
    let program = iter
        .next()
        .expect("nix develop command wrapper should include a program");
    let mut command = codex_cli_command(program);
    command.args(iter);
    if let Some(worktree) = worktree {
        command.current_dir(worktree);
    }
    command
}

fn apply_resolved_env_to_codex_login(
    command: &mut tokio::process::Command,
    workspace_env: Option<&CodexLoginWorkspaceEnv>,
) {
    if let Some(CodexLoginWorkspaceEnv { worktree, resolved }) = workspace_env {
        command.current_dir(worktree);
        resolved.apply(command);
        command.env(
            "PATH",
            match resolved.vars.get("PATH") {
                Some(Some(provider_path)) => {
                    claudette::env::merge_path_with_enriched(provider_path)
                }
                _ => claudette::env::enriched_path(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use claudette::agent_backend::{AgentBackendKind, AgentBackendModel};
    use serde_json::{Value, json};

    use super::auto_detect::{
        BackendAutoDetection, auto_detect_disabled_key, codex_startup_models,
    };
    use super::codex_gate::{
        FIRST_CLASS_BACKENDS_PROMOTION_KEY, LEGACY_NATIVE_CODEX_BACKEND_ID,
        LEGACY_NATIVE_CODEX_SETTING_KEY, NATIVE_CODEX_SETTING_KEY,
    };
    use super::config::{
        SETTINGS_KEY, backend_kind_hash_key, read_unknown_passthrough,
        resolve_backend_list_default, runtime_hash, select_backend_for_request,
    };
    use super::discovery::{
        codex_models_from_debug_catalog, codex_native_models_from_app_server,
        ensure_codex_native_authenticated, filter_openai_models, is_official_openai_base,
        models_from_openai_shape, openai_api_url,
    };
    use super::gateway::{
        anthropic_sse_body, gateway_auth_matches, gateway_route_requires_auth, route_path,
    };
    use super::gateway_translate::{
        GatewayUpstreamError, anthropic_error_type_for, anthropic_message_from_openai,
        codex_input_from_anthropic, codex_responses_url, openai_compatible_bearer_token,
        openai_compatible_default_base, openai_compatible_request_model, openai_response_from_sse,
        preflight_context_window_check, truncate_for_error_message,
        upstream_message_is_permanent_failure,
    };
    use super::runtime_dispatch::{
        append_custom_model_env, build_claude_code_direct_runtime, build_codex_app_server_runtime,
    };
    use super::*;

    fn model(id: &str) -> AgentBackendModel {
        AgentBackendModel {
            id: id.to_string(),
            label: id.to_string(),
            context_window_tokens: 400_000,
            discovered: true,
        }
    }

    #[test]
    fn codex_cli_command_centralizes_windows_safe_background_spawns() {
        let command = codex_cli_command("codex");
        assert_eq!(command.as_std().get_program(), "codex");
        assert!(
            command
                .as_std()
                .get_envs()
                .any(|(key, value)| key == "PATH" && value.is_some()),
            "Codex CLI probes should use Claudette's enriched PATH",
        );

        // Rust does not expose a stable getter for Windows creation flags on
        // `Command`, so keep a source-level tripwire around the constructor
        // that protects startup refresh, Settings refresh, and login-status
        // probes from allocating black cmd.exe windows in release builds.
        let source = include_str!("discovery.rs");
        let helper_start = source
            .find("fn codex_cli_command")
            .expect("helper should remain in the discovery submodule");
        let helper_end = source[helper_start..]
            .find("\n}\n\npub(super) fn filter_openai_models")
            .expect("helper should stay before the OpenAI model filter")
            + helper_start;
        assert!(
            source[helper_start..helper_end].contains("claudette::process::command(program)"),
            "Codex CLI helper must use the Windows-safe process constructor",
        );
    }

    #[test]
    fn codex_login_without_workspace_uses_default_codex_home() {
        let command = build_codex_login_command(OsStr::new("codex"), None);

        assert_eq!(command.as_std().get_current_dir(), None);
        assert_eq!(command.as_std().get_program(), "codex");
        assert_eq!(
            command.as_std().get_args().collect::<Vec<_>>(),
            vec![OsStr::new("login")]
        );
        assert!(
            !command
                .as_std()
                .get_envs()
                .any(|(key, _)| key == "CODEX_HOME"),
            "global login should not override the user's default CODEX_HOME",
        );
    }

    #[test]
    fn codex_login_missing_worktree_falls_back_to_default_codex_home() {
        let workspace = claudette::model::Workspace {
            id: "workspace-1".to_string(),
            repository_id: "repo-1".to_string(),
            name: "Restoring workspace".to_string(),
            branch_name: "main".to_string(),
            worktree_path: None,
            status: claudette::model::WorkspaceStatus::Active,
            agent_status: claudette::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: "2026-05-22T00:00:00.000Z".to_string(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        };

        assert_eq!(codex_login_worktree_path(&workspace), None);
        let command = build_codex_login_command(OsStr::new("codex"), None);

        assert_eq!(command.as_std().get_current_dir(), None);
        assert!(
            !command
                .as_std()
                .get_envs()
                .any(|(key, _)| key == "CODEX_HOME"),
            "missing-worktree login should fall back to the user's default CODEX_HOME",
        );
    }

    #[test]
    fn codex_login_with_workspace_uses_repo_local_codex_home() {
        let worktree = PathBuf::from("/tmp/speckit-worktree");
        let ctx = CodexLoginWorkspaceEnv {
            worktree: worktree.clone(),
            resolved: ResolvedEnv {
                vars: HashMap::from([("CODEX_HOME".to_string(), Some(".codex".to_string()))]),
                sources: Vec::new(),
            },
        };

        let command = build_codex_login_command(OsStr::new("codex"), Some(&ctx));

        assert_eq!(command.as_std().get_program(), "codex");
        assert_eq!(
            command.as_std().get_args().collect::<Vec<_>>(),
            vec![OsStr::new("login")]
        );
        assert_eq!(command.as_std().get_current_dir(), Some(worktree.as_path()));
        let codex_home = command
            .as_std()
            .get_envs()
            .find_map(|(key, value)| (key == "CODEX_HOME").then_some(value))
            .flatten();
        assert_eq!(codex_home, Some(std::ffi::OsStr::new(".codex")));
    }

    #[test]
    fn codex_login_with_nix_devshell_uses_app_server_wrap() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("flake.nix"), "{}").unwrap();
        let ctx = CodexLoginWorkspaceEnv {
            worktree: tmp.path().to_path_buf(),
            resolved: ResolvedEnv {
                vars: HashMap::from([("CODEX_HOME".to_string(), Some(".codex".to_string()))]),
                sources: vec![claudette::env_provider::ResolvedSource {
                    plugin_name: "env-nix-devshell".to_string(),
                    detected: true,
                    vars_contributed: 1,
                    cached: false,
                    evaluated_at: std::time::SystemTime::now(),
                    error: None,
                }],
            },
        };

        let command = build_codex_login_command(OsStr::new("codex"), Some(&ctx));

        assert_eq!(command.as_std().get_current_dir(), Some(tmp.path()));
        if claudette::env::which_in_enriched_path("nix").is_ok() {
            assert!(
                command
                    .as_std()
                    .get_program()
                    .to_string_lossy()
                    .ends_with("nix"),
                "devshell Codex login should use the same nix develop wrapper as app-server"
            );
            assert_eq!(
                command
                    .as_std()
                    .get_args()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect::<Vec<_>>(),
                vec!["develop", "--command", "codex", "login"]
            );
            assert!(
                !command
                    .as_std()
                    .get_envs()
                    .any(|(key, _)| key == "CODEX_HOME"),
                "wrapped login should let the devshell provide CODEX_HOME just like app-server"
            );
            return;
        }

        let codex_home = command
            .as_std()
            .get_envs()
            .find_map(|(key, value)| (key == "CODEX_HOME").then_some(value))
            .flatten();
        assert_eq!(codex_home, Some(std::ffi::OsStr::new(".codex")));
    }

    #[test]
    fn codex_native_models_from_app_server_surface_picker_models() {
        let backend = AgentBackendConfig::builtin_codex_native();
        let models = codex_native_models_from_app_server(
            &backend,
            vec![
                claudette::agent::codex_app_server::CodexAppServerModel {
                    id: "gpt-hidden".to_string(),
                    label: "Hidden".to_string(),
                    hidden: true,
                    is_default: false,
                },
                claudette::agent::codex_app_server::CodexAppServerModel {
                    id: "gpt-5.3-codex".to_string(),
                    label: "GPT-5.3 Codex".to_string(),
                    hidden: false,
                    is_default: false,
                },
                claudette::agent::codex_app_server::CodexAppServerModel {
                    id: "gpt-5.4".to_string(),
                    label: "GPT-5.4".to_string(),
                    hidden: false,
                    is_default: true,
                },
            ],
            &[
                AgentBackendModel {
                    id: "gpt-5.4".to_string(),
                    label: "gpt-5.4".to_string(),
                    context_window_tokens: 272_000,
                    discovered: true,
                },
                AgentBackendModel {
                    id: "gpt-5.3-codex".to_string(),
                    label: "gpt-5.3-codex".to_string(),
                    context_window_tokens: 128_000,
                    discovered: true,
                },
            ],
        );

        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-5.4");
        assert_eq!(models[0].label, "GPT-5.4");
        assert!(models.iter().all(|model| model.discovered));
        assert_eq!(models[0].context_window_tokens, 272_000);
        assert_eq!(models[1].context_window_tokens, 128_000);
    }

    #[test]
    fn codex_native_models_leave_seed_models_untouched_when_server_returns_none() {
        let backend = AgentBackendConfig::builtin_codex_native();

        let models = codex_native_models_from_app_server(&backend, Vec::new(), &[]);

        assert!(models.is_empty());
    }

    #[test]
    fn codex_debug_catalog_prefers_effective_context_window() {
        let models = codex_models_from_debug_catalog(&json!({
            "models": [
                {
                    "slug": "gpt-5.4",
                    "display_name": "GPT-5.4",
                    "visibility": "list",
                    "context_window": 272000,
                    "max_context_window": 1000000
                },
                {
                    "slug": "gpt-5.3-codex-spark",
                    "display_name": "GPT-5.3-Codex-Spark",
                    "visibility": "list",
                    "context_window": 128000,
                    "max_context_window": 128000
                },
                {
                    "slug": "hidden",
                    "display_name": "Hidden",
                    "visibility": "hidden",
                    "context_window": 1
                }
            ]
        }))
        .expect("catalog parses");

        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-5.4");
        assert_eq!(models[0].context_window_tokens, 272_000);
        assert_eq!(models[1].id, "gpt-5.3-codex-spark");
        assert_eq!(models[1].context_window_tokens, 128_000);
    }

    #[test]
    fn codex_native_auth_requires_openai_account() {
        let account = claudette::agent::codex_app_server::CodexAppServerAccountStatus {
            authenticated: false,
            requires_openai_auth: true,
            account_type: None,
            email: None,
            plan_type: None,
        };

        let err = ensure_codex_native_authenticated(&account).expect_err("auth should fail");

        assert!(err.contains("codex login"));
    }

    #[test]
    fn codex_native_auth_accepts_chatgpt_account_requiring_openai_auth() {
        let account = claudette::agent::codex_app_server::CodexAppServerAccountStatus {
            authenticated: true,
            requires_openai_auth: true,
            account_type: Some("chatgpt".to_string()),
            email: Some("dev@example.com".to_string()),
            plan_type: Some("pro".to_string()),
        };

        ensure_codex_native_authenticated(&account).expect("chatgpt account is authenticated");
    }

    #[test]
    fn auto_detection_enables_detected_builtin_backends() {
        let db = Database::open_in_memory().expect("test db should open");
        let mut backends = load_backend_configs(&db).expect("backends should load");
        let detections = vec![
            BackendAutoDetection {
                backend_id: "codex".to_string(),
                detected: true,
                discovered_models: Vec::new(),
                warning: None,
            },
            BackendAutoDetection {
                backend_id: "ollama".to_string(),
                detected: true,
                discovered_models: vec![model("qwen3-coder")],
                warning: None,
            },
        ];

        let (changed, warnings) = apply_backend_auto_detections(&db, &mut backends, &detections)
            .expect("detections should apply");

        assert!(changed);
        assert!(warnings.is_empty());
        let codex = backends.iter().find(|b| b.id == "codex").expect("codex");
        let ollama = backends.iter().find(|b| b.id == "ollama").expect("ollama");
        assert!(codex.enabled);
        assert!(ollama.enabled);
        assert_eq!(ollama.default_model.as_deref(), Some("qwen3-coder"));
    }

    #[test]
    fn codex_startup_models_hydrate_seeded_models_for_auto_detection() {
        let mut backend = AgentBackendConfig::builtin_codex_native();
        backend.manual_models[0].label.clear();
        backend.manual_models[0].context_window_tokens = 0;

        let models = codex_startup_models(&backend);

        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "gpt-6.2-sol",
                "gpt-6.3-astra",
                "gpt-6.2-astra",
                "gpt-6-luna"
            ]
        );
        assert!(models.iter().all(|model| model.discovered));
        assert_eq!(models[0].label, "gpt-6.2-sol");
        assert_eq!(
            models[0].context_window_tokens,
            backend.context_window_default
        );
    }

    #[test]
    fn codex_startup_models_do_not_replace_existing_discovery_results() {
        let mut backend = AgentBackendConfig::builtin_codex_native();
        backend.discovered_models = vec![model("gpt-5.5")];

        assert!(codex_startup_models(&backend).is_empty());
    }

    #[test]
    fn auto_detection_overrides_old_disabled_rows_without_opt_out() {
        let db = Database::open_in_memory().expect("test db should open");
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = false;
        save_backend_configs(&db, &[ollama]).expect("config should save");
        let mut backends = load_backend_configs(&db).expect("backends should load");

        let (changed, _) = apply_backend_auto_detections(
            &db,
            &mut backends,
            &[BackendAutoDetection {
                backend_id: "ollama".to_string(),
                detected: true,
                discovered_models: Vec::new(),
                warning: None,
            }],
        )
        .expect("detections should apply");

        assert!(changed);
        assert!(
            backends
                .iter()
                .find(|backend| backend.id == "ollama")
                .expect("ollama")
                .enabled
        );
    }

    #[test]
    fn auto_detection_respects_manual_opt_out() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(&auto_detect_disabled_key("ollama"), "true")
            .expect("opt-out should save");
        let mut backends = load_backend_configs(&db).expect("backends should load");

        let (changed, _) = apply_backend_auto_detections(
            &db,
            &mut backends,
            &[BackendAutoDetection {
                backend_id: "ollama".to_string(),
                detected: true,
                discovered_models: vec![model("qwen3-coder")],
                warning: None,
            }],
        )
        .expect("detections should apply");

        assert!(!changed);
        let ollama = backends.iter().find(|b| b.id == "ollama").expect("ollama");
        assert!(!ollama.enabled);
        assert!(ollama.discovered_models.is_empty());
    }

    #[test]
    fn auto_detection_probe_plan_respects_manual_opt_outs_before_probe_work() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(&auto_detect_disabled_key("ollama"), "true")
            .expect("ollama opt-out should save");
        db.set_app_setting(&auto_detect_disabled_key(NATIVE_CODEX_BACKEND_ID), "true")
            .expect("codex opt-out should save");

        assert!(
            !should_probe_backend_auto_detection(&db, "ollama")
                .expect("ollama probe flag should load")
        );
        assert!(
            !should_probe_backend_auto_detection(&db, LEGACY_NATIVE_CODEX_BACKEND_ID)
                .expect("legacy codex probe flag should load")
        );
        assert!(
            should_probe_backend_auto_detection(&db, "openai-api")
                .expect("openai-api probe flag should load")
        );
        let skipped = skipped_backend_auto_detection("ollama");
        assert_eq!(skipped.backend_id, "ollama");
        assert!(!skipped.detected);
        assert!(skipped.discovered_models.is_empty());
    }

    #[test]
    fn codex_auto_detection_can_restore_disabled_gate_without_opt_out() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(FIRST_CLASS_BACKENDS_PROMOTION_KEY, "true")
            .expect("promotion should save");
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "false")
            .expect("codex setting should save");
        db.set_app_setting(LEGACY_NATIVE_CODEX_SETTING_KEY, "false")
            .expect("legacy codex setting should save");

        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "true")
            .expect("auto-detect should restore gate");
        db.set_app_setting(LEGACY_NATIVE_CODEX_SETTING_KEY, "true")
            .expect("auto-detect should restore legacy gate");
        let mut backends = load_backend_configs(&db).expect("backends should load");
        let (changed, _) = apply_backend_auto_detections(
            &db,
            &mut backends,
            &[BackendAutoDetection {
                backend_id: "codex".to_string(),
                detected: true,
                discovered_models: Vec::new(),
                warning: None,
            }],
        )
        .expect("detections should apply");

        assert!(!changed);
        assert!(
            backends
                .iter()
                .find(|backend| backend.id == "codex")
                .expect("codex")
                .enabled
        );
    }

    #[test]
    fn tolerant_load_skips_unknown_kind_and_preserves_passthrough() {
        // Simulates a stored backend whose `kind` this build doesn't
        // recognize (e.g. a removed kind like `pi_sdk` / `lm_studio` on a
        // downgrade, or a future kind). The unknown entry must NOT take
        // down the rest of the panel — valid entries (and the built-in
        // defaults) should still load.
        let db = Database::open_in_memory().expect("test db should open");
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = true;
        let mut ollama_value = serde_json::to_value(&ollama).expect("ollama serializes");
        // Pollute the entry with a future-only field to also verify
        // serde tolerates additive fields (it does, by default —
        // deny_unknown_fields is not set on AgentBackendConfig).
        ollama_value
            .as_object_mut()
            .expect("object")
            .insert("future_only_field".to_string(), serde_json::json!(7));

        let unknown_value = serde_json::json!({
            "id": "future-thing",
            "label": "Future Thing",
            "kind": "totally_new_backend",
            "enabled": true
        });

        let raw = serde_json::Value::Array(vec![ollama_value, unknown_value]);
        db.set_app_setting(SETTINGS_KEY, &raw.to_string())
            .expect("seed should save");

        let loaded = load_backend_configs_tolerant(&db).expect("tolerant load should succeed");

        // Ollama applied on top of the default.
        let ollama = loaded
            .backends
            .iter()
            .find(|b| b.id == "ollama")
            .expect("ollama survived tolerant load");
        assert!(ollama.enabled);

        // Anthropic default still present (loader merges into defaults).
        assert!(loaded.backends.iter().any(|b| b.id == "anthropic"));

        // Unknown entry observable via the read helper, not dropped.
        let passthrough = read_unknown_passthrough(&db).expect("passthrough read should succeed");
        assert_eq!(passthrough.len(), 1);
        assert_eq!(
            passthrough[0].get("id").and_then(Value::as_str),
            Some("future-thing")
        );

        // User-visible warning names the offending id+kind.
        assert_eq!(loaded.warnings.len(), 1);
        let warning = &loaded.warnings[0];
        assert!(
            warning.contains("future-thing") && warning.contains("totally_new_backend"),
            "warning should name the offending entry: {warning}"
        );
    }

    /// Seed the stored blob with the two retired kinds plus a genuinely
    /// unknown one, so every assertion can check that "retired" and
    /// "unknown" stay on different code paths.
    fn seed_retired_and_unknown_entries(db: &Database) {
        let raw = serde_json::Value::Array(vec![
            json!({ "id": "pi", "label": "Pi", "kind": "pi_sdk", "enabled": true }),
            json!({ "id": "lm-studio", "label": "LM Studio", "kind": "lm_studio", "enabled": true }),
            json!({ "id": "future-thing", "label": "Future", "kind": "totally_new_backend" }),
        ]);
        db.set_app_setting(SETTINGS_KEY, &raw.to_string())
            .expect("seed should save");
    }

    #[test]
    fn tolerant_load_drops_retired_kinds_without_warning() {
        // Pi / LM Studio were removed for good, so a stored entry is dead
        // config rather than a forward-compat passthrough. It must not
        // raise the "some saved backend entries weren't loaded" banner —
        // there is no build coming that would revive it. A genuinely
        // unknown kind in the same blob must still warn.
        let db = Database::open_in_memory().expect("test db should open");
        seed_retired_and_unknown_entries(&db);

        let loaded = load_backend_configs_tolerant(&db).expect("tolerant load should succeed");

        assert!(!loaded.backends.iter().any(|b| b.id == "pi"));
        assert!(!loaded.backends.iter().any(|b| b.id == "lm-studio"));
        assert_eq!(
            loaded.warnings.len(),
            1,
            "only the unknown kind should warn: {:?}",
            loaded.warnings
        );
        assert!(loaded.warnings[0].contains("future-thing"));

        // Retired kinds are excluded from passthrough; the unknown one is not.
        let passthrough = read_unknown_passthrough(&db).expect("passthrough read should succeed");
        assert_eq!(passthrough.len(), 1);
        assert_eq!(
            passthrough[0].get("id").and_then(Value::as_str),
            Some("future-thing")
        );
    }

    #[test]
    fn save_drops_retired_kinds_but_keeps_unknown_passthrough() {
        let db = Database::open_in_memory().expect("test db should open");
        seed_retired_and_unknown_entries(&db);

        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = true;
        save_backend_configs(&db, &[ollama]).expect("save should succeed");

        let raw = db
            .get_app_setting(SETTINGS_KEY)
            .expect("read should succeed")
            .expect("blob should exist");
        let entries: Vec<Value> = serde_json::from_str(&raw).expect("blob should parse");
        let ids: Vec<&str> = entries
            .iter()
            .filter_map(|entry| entry.get("id").and_then(Value::as_str))
            .collect();
        assert!(ids.contains(&"ollama"));
        assert!(
            ids.contains(&"future-thing"),
            "unknown kind still preserved"
        );
        assert!(!ids.contains(&"pi"));
        assert!(!ids.contains(&"lm-studio"));
    }

    #[test]
    fn purge_retired_backend_settings_clears_every_stored_trace() {
        let db = Database::open_in_memory().expect("test db should open");
        seed_retired_and_unknown_entries(&db);
        db.set_app_setting("default_agent_backend", "pi")
            .expect("default should save");
        db.set_app_setting(&auto_detect_disabled_key("lm-studio"), "true")
            .expect("opt-out should save");

        purge_retired_backend_settings(&db).expect("purge should succeed");

        let raw = db
            .get_app_setting(SETTINGS_KEY)
            .expect("read should succeed")
            .expect("blob should exist");
        let entries: Vec<Value> = serde_json::from_str(&raw).expect("blob should parse");
        assert_eq!(entries.len(), 1, "only the unknown entry survives");
        assert_eq!(
            entries[0].get("id").and_then(Value::as_str),
            Some("future-thing")
        );
        assert_eq!(
            db.get_app_setting("default_agent_backend")
                .expect("read should succeed"),
            None
        );
        assert_eq!(
            db.get_app_setting(&auto_detect_disabled_key("lm-studio"))
                .expect("read should succeed"),
            None
        );

        // Idempotent: a second pass has nothing left to rewrite.
        purge_retired_backend_settings(&db).expect("second purge should succeed");
        let after = db
            .get_app_setting(SETTINGS_KEY)
            .expect("read should succeed")
            .expect("blob should exist");
        assert_eq!(after, raw);
    }

    #[test]
    fn purge_leaves_unrelated_settings_alone() {
        let db = Database::open_in_memory().expect("test db should open");
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = true;
        save_backend_configs(&db, &[ollama]).expect("save should succeed");
        db.set_app_setting("default_agent_backend", "ollama")
            .expect("default should save");
        let before = db
            .get_app_setting(SETTINGS_KEY)
            .expect("read should succeed");

        purge_retired_backend_settings(&db).expect("purge should succeed");

        assert_eq!(
            db.get_app_setting(SETTINGS_KEY)
                .expect("read should succeed"),
            before
        );
        assert_eq!(
            db.get_app_setting("default_agent_backend")
                .expect("read should succeed"),
            Some("ollama".to_string())
        );
    }

    #[test]
    fn purge_spares_a_live_backend_that_reuses_a_retired_id() {
        // `pi` is a dead *kind*, not a reserved *id*. A user-defined
        // backend is free to be named `pi`, and the id-keyed settings
        // (default selection, auto-detect opt-out) must survive for it.
        let db = Database::open_in_memory().expect("test db should open");
        let raw = serde_json::Value::Array(vec![
            json!({ "id": "pi", "label": "Pi", "kind": "pi_sdk", "enabled": true }),
            json!({
                "id": "pi",
                "label": "My Pi Proxy",
                "kind": "custom_openai",
                "enabled": true
            }),
        ]);
        db.set_app_setting(SETTINGS_KEY, &raw.to_string())
            .expect("seed should save");
        db.set_app_setting("default_agent_backend", "pi")
            .expect("default should save");
        db.set_app_setting(&auto_detect_disabled_key("pi"), "true")
            .expect("opt-out should save");

        purge_retired_backend_settings(&db).expect("purge should succeed");

        let stored = db
            .get_app_setting(SETTINGS_KEY)
            .expect("read should succeed")
            .expect("blob should exist");
        let entries: Vec<Value> = serde_json::from_str(&stored).expect("blob should parse");
        assert_eq!(entries.len(), 1, "only the retired-kind entry is dropped");
        assert_eq!(
            entries[0].get("kind").and_then(Value::as_str),
            Some("custom_openai")
        );
        assert_eq!(
            db.get_app_setting("default_agent_backend")
                .expect("read should succeed"),
            Some("pi".to_string()),
            "the live `pi` backend keeps its default selection"
        );
        assert_eq!(
            db.get_app_setting(&auto_detect_disabled_key("pi"))
                .expect("read should succeed"),
            Some("true".to_string())
        );
    }

    #[test]
    fn purge_is_a_no_op_while_the_stored_blob_is_unreadable() {
        // A corrupt blob means we cannot tell which ids are live, and an
        // empty live-id set must not be read as "nothing claims `pi`" —
        // the user's custom `pi` backend may be sitting in that very JSON,
        // which the tolerant loader deliberately leaves in place for
        // external recovery. Nothing may be deleted until it parses again.
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(SETTINGS_KEY, "{ not valid json")
            .expect("seed should save");
        db.set_app_setting("default_agent_backend", "pi")
            .expect("default should save");
        db.set_app_setting(&auto_detect_disabled_key("pi"), "true")
            .expect("opt-out should save");

        purge_retired_backend_settings(&db).expect("purge should succeed");

        assert_eq!(
            db.get_app_setting(SETTINGS_KEY)
                .expect("read should succeed"),
            Some("{ not valid json".to_string()),
            "corrupt blob is left untouched for recovery"
        );
        assert_eq!(
            db.get_app_setting("default_agent_backend")
                .expect("read should succeed"),
            Some("pi".to_string()),
            "id-keyed settings survive while the blob is unreadable"
        );
        assert_eq!(
            db.get_app_setting(&auto_detect_disabled_key("pi"))
                .expect("read should succeed"),
            Some("true".to_string())
        );
    }

    #[test]
    fn purge_clears_orphaned_id_keyed_settings_when_no_blob_is_stored() {
        // No blob at all is a *known*-empty state, unlike a corrupt one:
        // nothing is stored, so a default naming a retired backend is a
        // genuine orphan and should go.
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting("default_agent_backend", "lm-studio")
            .expect("default should save");
        db.set_app_setting(&auto_detect_disabled_key("lm-studio"), "true")
            .expect("opt-out should save");

        purge_retired_backend_settings(&db).expect("purge should succeed");

        assert_eq!(
            db.get_app_setting("default_agent_backend")
                .expect("read should succeed"),
            None
        );
        assert_eq!(
            db.get_app_setting(&auto_detect_disabled_key("lm-studio"))
                .expect("read should succeed"),
            None
        );
    }

    #[test]
    fn retired_default_backend_falls_back_without_warning() {
        let backends = vec![AgentBackendConfig::builtin_anthropic()];
        let mut warnings = Vec::new();

        let resolved =
            resolve_backend_list_default(&backends, &mut warnings, "lm-studio".to_string());

        assert_eq!(resolved, "anthropic");
        assert!(warnings.is_empty(), "retired default should not warn");

        // A non-retired missing default still warns — the silent path is
        // scoped to backends we removed on purpose, not to typos or to a
        // backend hidden by a feature gate.
        let resolved =
            resolve_backend_list_default(&backends, &mut warnings, "some-other".to_string());
        assert_eq!(resolved, "anthropic");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn native_codex_gate_replaces_subscription_builtin() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "true")
            .expect("setting should save");

        let loaded = load_backend_configs(&db).expect("backends should load");

        assert!(loaded.iter().any(|b| b.id == "codex"));
        assert!(!loaded.iter().any(|b| b.id == "codex-subscription"));
        let codex = loaded
            .iter()
            .find(|b| b.id == "codex")
            .expect("native codex backend should be present");
        assert_eq!(codex.kind, AgentBackendKind::CodexNative);
        assert!(codex.model_discovery);
    }

    #[test]
    fn native_codex_gate_hides_stored_subscription_backend() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "true")
            .expect("setting should save");
        let mut legacy = AgentBackendConfig::builtin_codex_subscription();
        legacy.enabled = true;
        save_backend_configs(&db, &[legacy]).expect("legacy backend config should save");

        let loaded = load_backend_configs(&db).expect("backends should load");

        assert!(loaded.iter().any(|b| b.id == "codex"));
        assert!(!loaded.iter().any(|b| b.id == "codex-subscription"));
    }

    #[test]
    fn native_codex_gate_preserves_hidden_subscription_on_save() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "true")
            .expect("setting should save");
        let mut legacy = AgentBackendConfig::builtin_codex_subscription();
        legacy.enabled = true;
        legacy.default_model = Some("gpt-hidden-legacy".to_string());
        save_backend_configs(&db, &[legacy]).expect("legacy backend config should save");

        let loaded = load_backend_configs(&db).expect("backends should load");
        save_backend_configs(&db, &loaded).expect("active backends should save");

        let raw = db
            .get_app_setting(SETTINGS_KEY)
            .expect("settings should read")
            .expect("settings should exist");
        let entries: Vec<AgentBackendConfig> =
            serde_json::from_str(&raw).expect("settings should deserialize");
        let preserved = entries
            .iter()
            .find(|backend| backend.id == "codex-subscription")
            .expect("hidden legacy Codex config should survive save");
        assert!(preserved.enabled);
        assert_eq!(
            preserved.default_model.as_deref(),
            Some("gpt-hidden-legacy")
        );
    }

    #[test]
    fn legacy_codex_gate_hides_and_preserves_native_backend_on_save() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(FIRST_CLASS_BACKENDS_PROMOTION_KEY, "true")
            .expect("setting should save");
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "false")
            .expect("setting should save");
        let mut native = AgentBackendConfig::builtin_codex_native();
        native.enabled = true;
        native.default_model = Some("gpt-hidden-native".to_string());
        save_backend_configs(&db, &[native]).expect("native backend config should save");

        let loaded = load_backend_configs(&db).expect("backends should load");
        assert!(!loaded.iter().any(|b| b.id == "codex-subscription"));
        assert!(!loaded.iter().any(|b| b.id == "codex"));

        save_backend_configs(&db, &loaded).expect("active backends should save");

        let raw = db
            .get_app_setting(SETTINGS_KEY)
            .expect("settings should read")
            .expect("settings should exist");
        let entries: Vec<AgentBackendConfig> =
            serde_json::from_str(&raw).expect("settings should deserialize");
        let preserved = entries
            .iter()
            .find(|backend| backend.id == "codex")
            .expect("hidden native Codex config should survive save");
        assert!(preserved.enabled);
        assert_eq!(
            preserved.default_model.as_deref(),
            Some("gpt-hidden-native")
        );
    }

    #[test]
    fn native_codex_gate_aliases_legacy_subscription_requests() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "true")
            .expect("setting should save");
        let mut native = AgentBackendConfig::builtin_codex_native();
        native.enabled = true;
        save_backend_configs(&db, &[native]).expect("native backend config should save");

        let (backend_id, resolved_model) =
            resolve_backend_request_defaults(&db, Some("codex-subscription"), None)
                .expect("legacy codex request should resolve");

        assert_eq!(backend_id.as_deref(), Some("codex"));
        assert_eq!(resolved_model.as_deref(), Some("gpt-6.2-sol"));
    }

    #[test]
    fn disabled_codex_gate_rejects_native_requests_instead_of_aliasing_legacy() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(FIRST_CLASS_BACKENDS_PROMOTION_KEY, "true")
            .expect("setting should save");
        db.set_app_setting("alternative_backends_enabled", "true")
            .expect("setting should save");
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "false")
            .expect("setting should save");
        let mut legacy = AgentBackendConfig::builtin_codex_subscription();
        legacy.enabled = true;
        legacy.default_model = Some("gpt-5.3-codex".to_string());
        legacy.discovered_models = vec![model("gpt-5.3-codex")];
        save_backend_configs(&db, &[legacy]).expect("legacy backend config should save");

        let err = resolve_backend_request_defaults(&db, Some("experimental-codex"), None)
            .expect_err("native codex request should require the gate");

        assert!(err.contains("Codex is disabled"));
    }

    #[test]
    fn save_after_tolerant_load_round_trips_unknown_entry() {
        // Regression guard: a downgrade-then-upgrade cycle must not lose
        // a removed-backend config row. After an older build does a
        // tolerant load and then saves edits, the unknown entry must
        // still be present in SQLite for the newer build to pick up.
        let db = Database::open_in_memory().expect("test db should open");
        let raw = serde_json::json!([
            {
                "id": "future-thing",
                "label": "Future Thing",
                "kind": "totally_new_backend",
                "enabled": true,
                "some_future_field": 42
            }
        ]);
        db.set_app_setting(SETTINGS_KEY, &raw.to_string())
            .expect("seed should save");

        // Older build loads, then saves an unrelated edit (toggling
        // ollama on). The unknown entry should ride along.
        let mut backends = load_backend_configs(&db).expect("tolerant load should succeed");
        let ollama = backends
            .iter_mut()
            .find(|b| b.id == "ollama")
            .expect("default ollama present");
        ollama.enabled = true;
        // The default `builtin_ollama` ships with empty discovered models,
        // so save filters cleanly without needing extra fixture mutation.
        save_backend_configs(&db, &backends).expect("save should succeed");

        let stored_raw = db
            .get_app_setting(SETTINGS_KEY)
            .expect("stored value should read")
            .expect("stored value should exist");
        let stored: Vec<Value> =
            serde_json::from_str(&stored_raw).expect("stored JSON should parse");

        let preserved = stored
            .iter()
            .find(|entry| entry.get("id").and_then(Value::as_str) == Some("future-thing"))
            .expect("unknown entry must round-trip through save");
        assert_eq!(
            preserved.get("kind").and_then(Value::as_str),
            Some("totally_new_backend")
        );
        // Even unknown future-only fields are preserved verbatim.
        assert_eq!(
            preserved.get("some_future_field").and_then(Value::as_i64),
            Some(42)
        );
    }

    #[test]
    fn tolerant_load_falls_back_when_top_level_json_is_garbage() {
        // If the stored blob is corrupt (truncated write, hand-edit
        // typo), the loader must not poison the panel — it returns
        // built-in defaults plus a warning, and crucially does NOT
        // overwrite the corrupt blob (so the user can recover it).
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(SETTINGS_KEY, "{not valid json")
            .expect("seed should save");

        let loaded = load_backend_configs_tolerant(&db).expect("tolerant load should succeed");

        assert!(loaded.backends.iter().any(|b| b.id == "anthropic"));
        let passthrough = read_unknown_passthrough(&db).expect("passthrough read should succeed");
        assert!(
            passthrough.is_empty(),
            "corrupt top-level JSON has no recoverable passthrough"
        );
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains("unreadable"));

        // Corrupt blob untouched on read.
        let still_there = db
            .get_app_setting(SETTINGS_KEY)
            .expect("read should succeed")
            .expect("value still stored");
        assert_eq!(still_there, "{not valid json");
    }

    #[test]
    fn save_after_corrupt_blob_writes_clean_list_and_loses_corrupt_value() {
        // Documents the corrupt-blob save behavior explicitly, since
        // it's the one path where this PR's tolerant loader IS allowed
        // to overwrite stored data: there's no recoverable structure
        // to splice unknowns from. Once a user save runs, the corrupt
        // bytes are gone — by design, with a warning surfaced on the
        // preceding read.
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(SETTINGS_KEY, "{still not valid json")
            .expect("seed should save");

        let mut backends = load_backend_configs(&db).expect("tolerant load should succeed");
        let ollama = backends
            .iter_mut()
            .find(|b| b.id == "ollama")
            .expect("default ollama present");
        ollama.enabled = true;
        save_backend_configs(&db, &backends).expect("save should succeed");

        let stored_raw = db
            .get_app_setting(SETTINGS_KEY)
            .expect("stored value should read")
            .expect("stored value should exist");
        // Now valid JSON, no passthrough.
        let stored: Vec<Value> = serde_json::from_str(&stored_raw).expect("stored JSON now parses");
        assert!(
            stored
                .iter()
                .all(|entry| serde_json::from_value::<AgentBackendConfig>(entry.clone()).is_ok()),
            "every entry post-save deserializes cleanly"
        );
    }

    #[test]
    fn tolerant_load_warns_per_unknown_entry_and_handles_missing_fields() {
        // Multiple unknown entries with different shapes — including
        // entries missing `id` or `kind` — should each get their own
        // warning and pass through cleanly. Pins the warning placeholder
        // strings (`<no id>` / `<no kind>`) so a later refactor doesn't
        // silently change diagnostic UX.
        let db = Database::open_in_memory().expect("test db should open");
        let raw = serde_json::json!([
            {
                "id": "future-a",
                "label": "Future A",
                "kind": "kind_alpha",
                "enabled": true
            },
            // Missing `kind` — falls into the err arm because
            // AgentBackendConfig requires it.
            {
                "id": "future-b",
                "label": "Future B",
                "enabled": false
            },
            // Missing `id` AND has an entirely unknown kind.
            {
                "label": "Future C",
                "kind": "kind_gamma"
            }
        ]);
        db.set_app_setting(SETTINGS_KEY, &raw.to_string())
            .expect("seed should save");

        let loaded = load_backend_configs_tolerant(&db).expect("tolerant load should succeed");
        assert_eq!(loaded.warnings.len(), 3, "one warning per unknown entry");

        // Placeholder strings stay stable.
        assert!(loaded.warnings.iter().any(|w| w.contains("future-a")));
        assert!(loaded.warnings.iter().any(|w| w.contains("kind_alpha")));
        assert!(loaded.warnings.iter().any(|w| w.contains("future-b")));
        assert!(loaded.warnings.iter().any(|w| w.contains("<no kind>")));
        assert!(loaded.warnings.iter().any(|w| w.contains("<no id>")));
        assert!(loaded.warnings.iter().any(|w| w.contains("kind_gamma")));

        // All three unknowns are observable as passthrough; nothing dropped.
        let passthrough = read_unknown_passthrough(&db).expect("passthrough read should succeed");
        assert_eq!(passthrough.len(), 3);
    }

    #[test]
    fn list_agent_backends_falls_back_when_default_points_to_skipped_unknown() {
        // Regression guard for a Copilot-flagged edge case: if the
        // user's `default_agent_backend` pointed to a backend whose
        // `kind` this build doesn't recognize, the entry is skipped
        // by tolerant load, and the UI would otherwise pre-select a
        // backend that isn't in the returned list. The response must
        // (a) override default_backend_id to a backend that exists,
        // (b) surface a warning, and (c) leave the persisted setting
        // unchanged so a build that does recognize the kind picks it
        // up cleanly.
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting("default_agent_backend", "future-thing")
            .expect("seed default should save");
        let raw = serde_json::json!([
            {
                "id": "future-thing",
                "label": "Future Thing",
                "kind": "totally_new_backend",
                "enabled": true
            }
        ]);
        db.set_app_setting(SETTINGS_KEY, &raw.to_string())
            .expect("seed should save");

        // Mirror what list_agent_backends and auto_detect_agent_backends
        // do post-load.
        let stored_default = db
            .get_app_setting("default_agent_backend")
            .expect("read default")
            .expect("default present");
        let mut loaded = load_backend_configs_tolerant(&db).expect("tolerant load should succeed");
        let default_backend_id =
            resolve_backend_list_default(&loaded.backends, &mut loaded.warnings, stored_default);

        // Fallback wired up correctly.
        assert_eq!(default_backend_id, "anthropic");
        assert!(loaded.backends.iter().any(|b| b.id == "anthropic"));

        // Two warnings: one from the per-entry skip, one from the
        // default-pointer fallback.
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("future-thing") && w.contains("falling back")),
            "warnings should include the default-fallback diagnostic"
        );
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("totally_new_backend")),
            "warnings should still include the per-entry skip diagnostic"
        );

        // Persisted default-setting untouched — a build that does
        // recognize `totally_new_backend` will see the user's choice
        // come back automatically.
        let still_stored = db
            .get_app_setting("default_agent_backend")
            .expect("read default after")
            .expect("default still present");
        assert_eq!(still_stored, "future-thing");
    }

    #[test]
    fn backend_list_default_aliases_legacy_codex_to_available_native_backend() {
        let mut warnings = Vec::new();
        let backends = vec![
            AgentBackendConfig::builtin_anthropic(),
            AgentBackendConfig::builtin_codex_native(),
        ];

        let default_backend_id = resolve_backend_list_default(
            &backends,
            &mut warnings,
            LEGACY_NATIVE_CODEX_BACKEND_ID.to_string(),
        );

        assert_eq!(default_backend_id, NATIVE_CODEX_BACKEND_ID);
        assert!(warnings.is_empty());
    }

    #[test]
    fn save_agent_backend_command_path_preserves_unknown_entries() {
        // Closer to the production path than save_after_tolerant_load_…:
        // simulates what `save_agent_backend` does (load → mutate one
        // known backend → save) starting from a blob that already
        // contains an unknown entry. Pins that the unknown entry
        // survives the full load/merge/save round-trip a user toggle
        // would take.
        let db = Database::open_in_memory().expect("test db should open");
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = false;
        let ollama_value = serde_json::to_value(&ollama).expect("ollama serializes");
        let unknown = serde_json::json!({
            "id": "future-thing",
            "label": "Future Thing",
            "kind": "kind_omega",
            "enabled": true,
            "future_only_field": "preserved-value"
        });
        let raw = serde_json::Value::Array(vec![ollama_value, unknown]);
        db.set_app_setting(SETTINGS_KEY, &raw.to_string())
            .expect("seed should save");

        // Mirror save_agent_backend's body: load_backend_configs →
        // mutate the matching slot → save_backend_configs.
        let mut backends = load_backend_configs(&db).expect("tolerant load should succeed");
        let slot = backends
            .iter_mut()
            .find(|b| b.id == "ollama")
            .expect("ollama present");
        slot.enabled = true;
        save_backend_configs(&db, &backends).expect("save should succeed");

        let stored_raw = db
            .get_app_setting(SETTINGS_KEY)
            .expect("read should succeed")
            .expect("value present");
        let stored: Vec<Value> = serde_json::from_str(&stored_raw).expect("JSON parses post-save");

        let preserved = stored
            .iter()
            .find(|e| e.get("id").and_then(Value::as_str) == Some("future-thing"))
            .expect("unknown entry survived save_agent_backend-like flow");
        assert_eq!(
            preserved.get("future_only_field").and_then(Value::as_str),
            Some("preserved-value"),
            "future-only fields preserved verbatim"
        );

        // And the user's edit landed.
        let post_load = load_backend_configs(&db).expect("post-save load should succeed");
        let ollama_after = post_load
            .iter()
            .find(|b| b.id == "ollama")
            .expect("ollama present");
        assert!(ollama_after.enabled);
    }

    #[test]
    fn runtime_hash_changes_with_backend_model_and_secret() {
        let backend = AgentBackendConfig::builtin_ollama();
        let a = runtime_hash(&backend, Some("one"), Some("qwen"));
        let b = runtime_hash(&backend, Some("two"), Some("qwen"));
        let c = runtime_hash(&backend, Some("two"), Some("glm"));
        assert_ne!(a, b);
        assert_ne!(b, c);
    }

    #[test]
    fn gateway_routing_classification_pinned() {
        // Sanity-check the routing matrix to catch a copy-paste
        // misclassification of a kind.
        assert!(AgentBackendKind::Anthropic.is_anthropic_compatible());
        assert!(AgentBackendKind::Ollama.is_anthropic_compatible());
        assert!(AgentBackendKind::CustomAnthropic.is_anthropic_compatible());
        assert!(AgentBackendKind::OpenAiApi.needs_gateway());
        assert!(AgentBackendKind::CodexSubscription.needs_gateway());
        assert!(AgentBackendKind::CustomOpenAi.needs_gateway());
    }

    #[test]
    fn runtime_hash_changes_when_discovered_context_window_changes() {
        // A discovered model's context window can change between refreshes;
        // the gateway must respawn on that change so the pre-flight check
        // doesn't keep using the stale context size.
        let mut backend = AgentBackendConfig::builtin_openai_api();
        backend.discovered_models = vec![AgentBackendModel {
            id: "qwen3.6-35b-a3b-ud-mlx".to_string(),
            label: "qwen3.6-35b-a3b-ud-mlx".to_string(),
            context_window_tokens: 4096,
            discovered: true,
        }];
        let small = runtime_hash(&backend, None, Some("qwen3.6-35b-a3b-ud-mlx"));
        backend.discovered_models[0].context_window_tokens = 262_144;
        let large = runtime_hash(&backend, None, Some("qwen3.6-35b-a3b-ud-mlx"));
        assert_ne!(
            small, large,
            "context-window change must rotate the hash so ensure() respawns the gateway"
        );
    }

    #[test]
    fn backend_kind_hash_key_uses_stable_wire_values() {
        assert_eq!(
            backend_kind_hash_key(AgentBackendKind::Anthropic),
            "anthropic"
        );
        assert_eq!(
            backend_kind_hash_key(AgentBackendKind::CodexSubscription),
            "codex_subscription"
        );
        assert_eq!(
            backend_kind_hash_key(AgentBackendKind::CustomOpenAi),
            "custom_openai"
        );
    }

    #[test]
    fn gateway_auth_accepts_bearer_or_x_api_key_token() {
        let bearer = "POST /v1/messages HTTP/1.1\r\nAuthorization: Bearer abc123\r\n\r\n";
        let x_api_key = "GET /v1/models HTTP/1.1\r\nx-api-key: abc123\r\n\r\n";
        assert!(gateway_auth_matches(bearer, "abc123"));
        assert!(gateway_auth_matches(x_api_key, "abc123"));
        assert!(!gateway_auth_matches(bearer, "wrong"));
    }

    #[test]
    fn gateway_auth_required_for_backend_api_routes_only() {
        assert!(!gateway_route_requires_auth("GET", "/health"));
        assert!(!gateway_route_requires_auth("HEAD", "/"));
        assert!(gateway_route_requires_auth("GET", "/v1/models"));
        assert!(gateway_route_requires_auth("POST", "/v1/messages"));
    }

    #[test]
    fn custom_model_env_is_added_for_non_anthropic_backends() {
        let mut env = Vec::new();
        append_custom_model_env(
            &mut env,
            &AgentBackendConfig::builtin_codex_subscription(),
            Some("gpt-5.4"),
        );
        assert!(env.contains(&(
            "ANTHROPIC_CUSTOM_MODEL_OPTION".to_string(),
            "gpt-5.4".to_string()
        )));
        assert!(env.contains(&(
            "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME".to_string(),
            "gpt-5.4".to_string()
        )));
        assert!(env.contains(&(
            "CLAUDE_CODE_SUBAGENT_MODEL".to_string(),
            "gpt-5.4".to_string()
        )));
    }

    #[test]
    fn custom_model_env_is_not_added_for_anthropic_backend() {
        let mut env = Vec::new();
        append_custom_model_env(
            &mut env,
            &AgentBackendConfig::builtin_anthropic(),
            Some("sonnet"),
        );
        assert!(env.is_empty());
    }

    #[test]
    fn backend_selection_infers_provider_from_selected_model() {
        let anthropic = AgentBackendConfig::builtin_anthropic();
        let mut openai = AgentBackendConfig::builtin_openai_api();
        openai.enabled = false;
        openai.discovered_models = vec![model("gpt-5.4")];
        let mut codex = AgentBackendConfig::builtin_codex_subscription();
        codex.enabled = true;
        codex.discovered_models = vec![model("gpt-5.4")];
        let backends = vec![anthropic, openai, codex];

        let inferred =
            select_backend_for_request(&backends, Some("anthropic"), Some("gpt-5.4"), None)
                .expect("backend should infer from model");
        assert_eq!(inferred.id, "codex-subscription");

        let fallback = select_backend_for_request(&backends, None, Some("sonnet"), None)
            .expect("unknown model should use anthropic default");
        assert_eq!(fallback.id, "anthropic");
    }

    #[test]
    fn claude_code_selection_is_not_hijacked_by_an_endpoint_listing_the_same_model() {
        // Regression (#1054): once the OpenAI API card listed every model a
        // compatible endpoint reports, an endpoint proxying Claude put
        // `claude-fable-5-2` in its list. Picking Fable 5.2 under Claude Code
        // sends backend "anthropic", and the model-id inference moved the
        // session onto the OpenAI card's gateway.
        let anthropic = AgentBackendConfig::builtin_anthropic();
        let mut openai = AgentBackendConfig::builtin_openai_api();
        openai.enabled = true;
        openai.default_model = Some("opus".to_string());
        openai.discovered_models = vec![
            model("claude-fable-5-2"),
            model("claude-opus-5[1m]"),
            model("sonnet"),
            model("glm-5.3"),
        ];
        let backends = vec![anthropic, openai];
        let select = |backend: Option<&str>, model: &str, default: Option<&str>| {
            select_backend_for_request(&backends, backend, Some(model), default)
                .expect("a backend resolves")
                .id
        };

        // An explicit Claude Code choice always stays on Anthropic, even
        // when the endpoint is the default backend.
        for id in ["claude-fable-5-2", "claude-opus-5[1m]", "sonnet", "opus"] {
            assert_eq!(select(Some("anthropic"), id, None), "anthropic", "{id}");
            assert_eq!(
                select(Some("anthropic"), id, Some("openai-api")),
                "anthropic",
                "{id} with the endpoint as default backend",
            );
        }
        // An explicit choice of the endpoint still reaches the endpoint.
        assert_eq!(
            select(Some("openai-api"), "claude-fable-5-2", None),
            "openai-api"
        );
        // No backend named: a Claude Code model is Anthropic's unless the
        // user made the endpoint their default backend.
        assert_eq!(select(None, "claude-fable-5-2", None), "anthropic");
        assert_eq!(
            select(None, "claude-fable-5-2", Some("anthropic")),
            "anthropic"
        );
        assert_eq!(
            select(None, "claude-fable-5-2", Some("openai-api")),
            "openai-api"
        );
        // Models Claude Code does not own keep inferring as before.
        assert_eq!(select(Some("anthropic"), "glm-5.3", None), "openai-api");
        assert_eq!(select(None, "glm-5.3", None), "openai-api");
    }

    #[test]
    fn backend_defaults_resolve_openai_default_model_for_empty_request() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting("alternative_backends_enabled", "true")
            .expect("setting should save");
        db.set_app_setting("default_agent_backend", "openai-api")
            .expect("setting should save");
        db.set_app_setting("default_model", "gpt-5.4")
            .expect("setting should save");

        let mut openai = AgentBackendConfig::builtin_openai_api();
        openai.enabled = true;
        openai.default_model = Some("gpt-5.3-codex".to_string());
        openai.discovered_models = vec![model("gpt-5.3-codex"), model("gpt-5.4")];
        save_backend_configs(&db, &[openai]).expect("backend config should save");

        let (backend_id, resolved_model) =
            resolve_backend_request_defaults(&db, None, None).expect("defaults should resolve");

        assert_eq!(backend_id.as_deref(), Some("openai-api"));
        assert_eq!(resolved_model.as_deref(), Some("gpt-5.4"));
    }

    #[test]
    fn backend_defaults_ignore_stale_global_model_for_non_anthropic_backend() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting("alternative_backends_enabled", "true")
            .expect("setting should save");
        db.set_app_setting("default_agent_backend", "openai-api")
            .expect("setting should save");
        db.set_app_setting("default_model", "claude-opus-4-7")
            .expect("setting should save");

        let mut openai = AgentBackendConfig::builtin_openai_api();
        openai.enabled = true;
        openai.default_model = Some("gpt-5.3-codex".to_string());
        openai.discovered_models = vec![model("gpt-5.3-codex"), model("gpt-5.4")];
        save_backend_configs(&db, &[openai]).expect("backend config should save");

        let (backend_id, resolved_model) =
            resolve_backend_request_defaults(&db, None, None).expect("defaults should resolve");

        assert_eq!(backend_id.as_deref(), Some("openai-api"));
        assert_eq!(resolved_model.as_deref(), Some("gpt-5.3-codex"));
    }

    #[test]
    fn backend_defaults_fill_model_for_provider_only_request() {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting("alternative_backends_enabled", "true")
            .expect("setting should save");

        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = true;
        ollama.discovered_models = vec![model("qwen3-coder")];
        save_backend_configs(&db, &[ollama]).expect("backend config should save");

        let (backend_id, resolved_model) =
            resolve_backend_request_defaults(&db, Some("ollama"), None)
                .expect("provider-only request should resolve");

        assert_eq!(backend_id.as_deref(), Some("ollama"));
        assert_eq!(resolved_model.as_deref(), Some("qwen3-coder"));
    }

    #[test]
    fn openai_response_maps_text_to_anthropic_message() {
        let mapped = anthropic_message_from_openai(
            "gpt-test",
            json!({"id":"resp_1","output_text":"hello","usage":{"input_tokens":3,"output_tokens":4}}),
            false,
        );
        assert_eq!(mapped["message"]["content"][0]["text"], "hello");
        assert_eq!(mapped["message"]["usage"]["input_tokens"], 3);
    }

    #[test]
    fn openai_response_does_not_duplicate_streamed_and_final_text() {
        let mapped = anthropic_message_from_openai(
            "gpt-test",
            json!({
                "id":"resp_1",
                "output_text":"hello",
                "output":[{
                    "type":"message",
                    "content":[{"type":"output_text","text":"hello"}]
                }],
                "usage":{"input_tokens":3,"output_tokens":4}
            }),
            false,
        );
        let content = mapped["message"]["content"]
            .as_array()
            .expect("content should be an array");
        assert_eq!(content.len(), 1);
        assert_eq!(content[0]["text"], "hello");
    }

    #[test]
    fn openai_compatible_request_model_maps_claude_subagent_alias_to_backend_model() {
        let mut codex = AgentBackendConfig::builtin_codex_subscription();
        codex.default_model = Some("gpt-5.5".to_string());
        codex.discovered_models = vec![model("gpt-5.5")];

        let resolved =
            openai_compatible_request_model(&codex, &json!({"model": "sonnet", "messages": []}))
                .expect("model should resolve");

        assert_eq!(resolved, "gpt-5.5");
    }

    #[test]
    fn openai_compatible_request_model_keeps_known_backend_model() {
        let mut codex = AgentBackendConfig::builtin_codex_subscription();
        codex.default_model = Some("gpt-5.5".to_string());
        codex.discovered_models = vec![model("gpt-5.5"), model("gpt-5.4")];

        let resolved =
            openai_compatible_request_model(&codex, &json!({"model": "gpt-5.4", "messages": []}))
                .expect("model should resolve");

        assert_eq!(resolved, "gpt-5.4");
    }

    #[test]
    fn openai_compatible_request_model_keeps_unknown_non_claude_model() {
        let codex = AgentBackendConfig::builtin_codex_subscription();

        let resolved = openai_compatible_request_model(
            &codex,
            &json!({"model": "future-gpt", "messages": []}),
        )
        .expect("model should resolve");

        assert_eq!(resolved, "future-gpt");
    }

    #[test]
    fn openai_api_url_adds_v1_once() {
        assert_eq!(
            openai_api_url("https://api.openai.com", "models"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            openai_api_url("https://example.test/v1/", "/responses"),
            "https://example.test/v1/responses"
        );
    }

    #[test]
    fn gateway_route_path_ignores_claude_code_query_flags() {
        assert_eq!(route_path("/v1/messages?beta=true"), "/v1/messages");
        assert_eq!(route_path("/v1/models?limit=1000"), "/v1/models");
        assert_eq!(route_path("/health"), "/health");
    }

    #[test]
    fn codex_responses_url_matches_chatgpt_codex_shapes() {
        assert_eq!(
            codex_responses_url(None),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(
            codex_responses_url(Some("https://chatgpt.com/backend-api")),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(
            codex_responses_url(Some("https://chatgpt.com/backend-api/codex")),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(
            codex_responses_url(Some("https://chatgpt.com/backend-api/codex/responses")),
            "https://chatgpt.com/backend-api/codex/responses"
        );
    }

    #[test]
    fn codex_input_uses_responses_text_parts() {
        let input = codex_input_from_anthropic(&json!({
            "messages": [
                {"role": "user", "content": [{"type": "text", "text": "hello"}]},
                {"role": "assistant", "content": [{"type": "text", "text": "hi"}]}
            ]
        }));
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[0]["content"][0]["type"], "input_text");
        assert_eq!(input[0]["content"][0]["text"], "hello");
        assert_eq!(input[1]["type"], "message");
        assert_eq!(input[1]["content"][0]["type"], "output_text");
        assert_eq!(input[1]["content"][0]["text"], "hi");
    }

    #[test]
    fn codex_input_preserves_tool_calls_and_results() {
        let input = codex_input_from_anthropic(&json!({
            "messages": [
                {"role": "assistant", "content": [
                    {"type": "text", "text": "I'll read it."},
                    {"type": "tool_use", "id": "toolu_1", "name": "Read", "input": {"path": "README.md"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": "contents"}
                ]}
            ]
        }));

        assert_eq!(input[0]["type"], "message");
        assert_eq!(input[0]["content"][0]["text"], "I'll read it.");
        assert_eq!(input[1]["type"], "function_call");
        assert_eq!(input[1]["call_id"], "toolu_1");
        assert_eq!(input[1]["name"], "Read");
        assert_eq!(input[1]["arguments"], r#"{"path":"README.md"}"#);
        assert_eq!(input[2]["type"], "function_call_output");
        assert_eq!(input[2]["call_id"], "toolu_1");
        assert_eq!(input[2]["output"], "contents");
    }

    #[test]
    fn openai_model_filter_keeps_text_and_codex_models() {
        let models = models_from_openai_shape(
            &json!({
                "data": [
                    {"id": "gpt-5.5"},
                    {"id": "gpt-5.5"},
                    {"id": "gpt-image-1"},
                    {"id": "text-embedding-3-large"},
                    {"id": "o4-mini"},
                    {"id": "codex-mini-latest"},
                    {"id": "whisper-1"}
                ]
            }),
            400_000,
        );
        let ids = filter_openai_models(models, true)
            .into_iter()
            .map(|model| model.id)
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["codex-mini-latest", "gpt-5.5", "o4-mini"]);
    }

    #[test]
    fn openai_compatible_endpoint_keeps_other_vendors_models() {
        // Regression: a custom base URL used to be filtered with OpenAI's own
        // `gpt-`/`o*`/`codex` prefix allowlist, hiding every other vendor's
        // model the endpoint served.
        let models = models_from_openai_shape(
            &json!({
                "data": [
                    {"id": "gpt-5.5"},
                    {"id": "claude-sonnet-4-5"},
                    {"id": "deepseek/deepseek-chat"},
                    {"id": "moonshotai/kimi-k2"},
                    {"id": "x-ai/grok-4"},
                    {"id": "x-ai/grok-4"},
                    {"id": "perplexity/sonar-deep-research"},
                    {"id": "text-embedding-3-large"},
                    {"id": "nomic-embed-text"},
                    {"id": "whisper-1"},
                    {"id": "cohere/rerank-v3.5"},
                    {"id": "gpt-image-1"}
                ]
            }),
            400_000,
        );
        let ids = filter_openai_models(models, false)
            .into_iter()
            .map(|model| model.id)
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            vec![
                "claude-sonnet-4-5",
                "deepseek/deepseek-chat",
                "gpt-5.5",
                "moonshotai/kimi-k2",
                "perplexity/sonar-deep-research",
                "x-ai/grok-4",
            ]
        );
    }

    #[test]
    fn only_api_openai_com_counts_as_the_official_openai_base() {
        assert!(is_official_openai_base(None));
        assert!(is_official_openai_base(Some("")));
        assert!(is_official_openai_base(Some("https://api.openai.com")));
        assert!(is_official_openai_base(Some("https://API.OpenAI.com/v1/")));

        assert!(!is_official_openai_base(Some("https://example.com/v1")));
        assert!(!is_official_openai_base(Some(
            "https://openrouter.ai/api/v1"
        )));
        assert!(!is_official_openai_base(Some("http://localhost:4000")));
        // A host that merely contains the official name is still a proxy.
        assert!(!is_official_openai_base(Some(
            "https://api.openai.com.example.com/v1"
        )));
        assert!(!is_official_openai_base(Some("example.com/v1")));
    }

    #[test]
    fn openai_shape_uses_the_context_window_an_endpoint_reports() {
        let models = models_from_openai_shape(
            &json!({
                "data": [
                    {"id": "plain"},
                    {"id": "openrouter-style", "context_length": 128_000},
                    {"id": "groq-style", "context_window": 131_072},
                    {"id": "vllm-style", "max_model_len": 32_768},
                    {"id": "zero", "context_length": 0},
                    {"id": "not-a-number", "context_length": "big"}
                ]
            }),
            400_000,
        );
        let windows = models
            .iter()
            .map(|model| (model.id.as_str(), model.context_window_tokens))
            .collect::<Vec<_>>();
        assert_eq!(
            windows,
            vec![
                ("plain", 400_000),
                ("openrouter-style", 128_000),
                ("groq-style", 131_072),
                ("vllm-style", 32_768),
                ("zero", 400_000),
                ("not-a-number", 400_000),
            ]
        );
    }

    #[test]
    fn openai_api_keeps_custom_model_ids_across_normalize_and_discovery() {
        // The OpenAI API card accepts custom model ids for compatible
        // endpoints whose `/v1/models` is incomplete. They used to be wiped
        // on every load and every refresh.
        let mut openai = AgentBackendConfig::builtin_openai_api();
        openai.manual_models = vec![model("team-private-model"), model("gpt-5.5")];
        let mut openai = normalize_backend(openai);
        assert_eq!(openai.manual_models.len(), 2);

        apply_discovered_models(&mut openai, vec![model("gpt-5.5"), model("gpt-5.4")]);
        assert_eq!(
            openai
                .manual_models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec!["team-private-model"],
            "a custom id the endpoint now reports is dropped; the rest survive",
        );
        assert_eq!(openai.discovered_models.len(), 2);

        // A custom id may be the card's default model and must stay it.
        openai.default_model = Some("team-private-model".to_string());
        apply_discovered_models(&mut openai, vec![model("gpt-5.5")]);
        assert_eq!(openai.default_model.as_deref(), Some("team-private-model"));
    }

    #[test]
    fn discovery_defaults_to_the_first_model_left_in_the_picker() {
        let mut openai = AgentBackendConfig::builtin_openai_api();
        openai.hidden_models = vec!["abliterated-flash".to_string(), "auto".to_string()];
        apply_discovered_models(
            &mut openai,
            vec![
                model("abliterated-flash"),
                model("auto"),
                model("claude-opus-5"),
            ],
        );
        assert_eq!(openai.default_model.as_deref(), Some("claude-opus-5"));

        // With every model unchecked there is nothing better than the first.
        let mut all_hidden = AgentBackendConfig::builtin_openai_api();
        all_hidden.hidden_models = vec!["a".to_string(), "b".to_string()];
        apply_discovered_models(&mut all_hidden, vec![model("a"), model("b")]);
        assert_eq!(all_hidden.default_model.as_deref(), Some("a"));

        // An existing, still-reported default is never moved.
        let mut kept = AgentBackendConfig::builtin_openai_api();
        kept.default_model = Some("b".to_string());
        kept.hidden_models = vec!["b".to_string()];
        apply_discovered_models(&mut kept, vec![model("a"), model("b")]);
        assert_eq!(kept.default_model.as_deref(), Some("b"));
    }

    #[test]
    fn built_in_discovery_backends_do_not_keep_manual_model_seeds() {
        let mut codex = AgentBackendConfig::builtin_codex_subscription();
        codex.manual_models = vec![model("any-future-model")];
        let normalized = normalize_backend(codex);
        assert!(normalized.manual_models.is_empty());

        let mut custom = AgentBackendConfig::builtin_openai_api();
        custom.kind = AgentBackendKind::CustomOpenAi;
        custom.manual_models = vec![model("team-private-model")];
        let normalized = normalize_backend(custom);
        assert_eq!(normalized.manual_models.len(), 1);
    }

    #[test]
    fn codex_sse_response_maps_to_openai_response() {
        let response = openai_response_from_sse(
            r#"data: {"type":"response.output_text.delta","delta":"hel"}
data: {"type":"response.output_text.delta","delta":"lo"}
data: {"type":"response.completed","response":{"id":"resp_1","usage":{"input_tokens":1,"output_tokens":2}}}
data: [DONE]
"#,
        )
        .expect("SSE should parse");
        assert_eq!(response["output_text"], "hello");
        assert_eq!(response["usage"]["output_tokens"], 2);
    }

    #[test]
    fn codex_sse_response_preserves_streamed_function_call_items() {
        let response = openai_response_from_sse(
            r#"data: {"type":"response.output_item.added","output_index":0,"item":{"id":"fc_1","type":"function_call","status":"in_progress","arguments":"","call_id":"call_1","name":"Read"}}
data: {"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"path\""}
data: {"type":"response.function_call_arguments.delta","output_index":0,"delta":":\"README.md\"}"}
data: {"type":"response.output_item.done","output_index":0,"item":{"id":"fc_1","type":"function_call","status":"completed","arguments":"{\"path\":\"README.md\"}","call_id":"call_1","name":"Read"}}
data: {"type":"response.completed","response":{"id":"resp_1","output":[],"usage":{"input_tokens":1,"output_tokens":2}}}
data: [DONE]
"#,
        )
        .expect("SSE should parse");

        assert_eq!(response["output"][0]["type"], "function_call");
        assert_eq!(response["output"][0]["call_id"], "call_1");
        assert_eq!(response["output"][0]["name"], "Read");
        assert_eq!(
            response["output"][0]["arguments"],
            r#"{"path":"README.md"}"#
        );
    }

    #[test]
    fn anthropic_sse_emits_text_delta_for_stream_json_consumers() {
        let body = anthropic_sse_body(&json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "gpt-test",
            "content": [{"type":"text","text":"hello"}],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }));
        assert!(body.contains(r#""message":{"content":[],"id":"msg_1""#));
        assert!(body.contains(r#""content_block":{"text":"","type":"text"}"#));
        assert!(body.contains(r#""delta":{"text":"hello","type":"text_delta"}"#));
    }

    #[test]
    fn anthropic_sse_emits_tool_input_json_delta_for_stream_json_consumers() {
        let body = anthropic_sse_body(&json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "gpt-test",
            "content": [{"type":"tool_use","id":"toolu_1","name":"Read","input":{"path":"README.md"}}],
            "stop_reason": "tool_use",
            "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }));

        assert!(body.contains(
            r#""content_block":{"id":"toolu_1","input":"","name":"Read","type":"tool_use"}"#
        ));
        assert!(body.contains(
            r#""delta":{"partial_json":"{\"path\":\"README.md\"}","type":"input_json_delta"}"#
        ));
    }

    #[test]
    fn openai_compatible_bearer_token_requires_a_real_secret() {
        // Every gateway backend that reaches `call_openai_responses`
        // (OpenAi, Codex, CustomOpenAi) requires a real API key — the
        // gateway does not substitute placeholders.
        assert_eq!(
            openai_compatible_bearer_token(Some("user-token")).as_deref(),
            Ok("user-token"),
            "user-supplied bearer must be forwarded as-is"
        );
        assert!(openai_compatible_bearer_token(None).is_err());

        // Default base URL still defined for compatibility with the
        // existing call site, but we no longer branch by kind because
        // every remaining gateway-routed backend that uses this default
        // points at the OpenAI API.
        assert_eq!(
            openai_compatible_default_base(AgentBackendKind::OpenAiApi),
            "https://api.openai.com"
        );
        assert_eq!(
            openai_compatible_default_base(AgentBackendKind::CustomOpenAi),
            "https://api.openai.com"
        );
    }

    #[test]
    fn gateway_upstream_error_unwraps_openai_error_message() {
        // An OpenAI-shaped error body for context-length overflow: the
        // message lives inside `error.message`; status is a 4xx so retries stop.
        let body = serde_json::json!({
            "error": {
                "message": "The number of tokens to keep from the initial \
                    prompt is greater than the context length. Try to load \
                    the model with a larger context length, or provide a \
                    shorter input",
                "type": "internal_error",
                "param": null,
                "code": "unknown",
            }
        })
        .to_string();
        let err = GatewayUpstreamError::from_upstream(400, &body);
        assert_eq!(
            err.status, 400,
            "4xx must propagate as 4xx so the SDK does not retry it"
        );
        assert!(
            err.message
                .contains("load the model with a larger context length"),
            "actual upstream message must reach the user, got: {}",
            err.message
        );
        assert!(
            !err.message.starts_with('{'),
            "raw JSON envelope must be unwrapped to error.message"
        );
    }

    #[test]
    fn gateway_upstream_error_falls_back_to_raw_body_when_unparseable() {
        // Plain-text upstream body (not JSON-shaped) must still reach the
        // user; we never silently drop it.
        let err = GatewayUpstreamError::from_upstream(500, "upstream went boom");
        assert_eq!(
            err.status, 502,
            "5xx upstream collapses to 502 (Bad Gateway) for the SDK"
        );
        assert_eq!(err.message, "upstream went boom");

        // Empty body still produces a useful message instead of a blank string.
        let err = GatewayUpstreamError::from_upstream(503, "");
        assert!(
            err.message.contains("503") && err.message.contains("no body"),
            "empty body fallback must mention the status, got: {}",
            err.message
        );
    }

    #[test]
    fn anthropic_error_type_for_routes_status_codes() {
        // Specific 4xx codes get their dedicated Anthropic types so
        // the SDK's retry classifier behaves correctly: 429 stays a
        // rate-limit error (retryable with backoff), 401/403 stay
        // permission/auth (non-retryable), 404 stays not_found.
        assert_eq!(anthropic_error_type_for(401), "authentication_error");
        assert_eq!(anthropic_error_type_for(403), "permission_error");
        assert_eq!(anthropic_error_type_for(404), "not_found_error");
        assert_eq!(anthropic_error_type_for(413), "request_too_large");
        assert_eq!(anthropic_error_type_for(429), "rate_limit_error");
        // Other 4xx fall back to invalid_request_error (the catch-all
        // for "your request is malformed and won't succeed on retry").
        assert_eq!(anthropic_error_type_for(400), "invalid_request_error");
        assert_eq!(anthropic_error_type_for(422), "invalid_request_error");
        // 5xx and anything else collapse to api_error so the SDK's
        // retry-with-backoff path stays in effect for transient outages.
        assert_eq!(anthropic_error_type_for(500), "api_error");
        assert_eq!(anthropic_error_type_for(502), "api_error");
        assert_eq!(anthropic_error_type_for(503), "api_error");
    }

    #[test]
    fn truncate_for_error_message_caps_runaway_payloads() {
        // Short payloads pass through unchanged.
        assert_eq!(truncate_for_error_message("hi"), "hi");

        // Payloads at the cap return as-is (no trailing marker).
        let exact = "x".repeat(512);
        assert_eq!(truncate_for_error_message(&exact), exact);

        // Anything longer is sliced to ≤512 chars and tagged with the
        // original byte count so the user knows the snippet is partial.
        let huge = "y".repeat(5_000);
        let truncated = truncate_for_error_message(&huge);
        assert!(truncated.contains("[truncated, 5000 bytes total]"));
        assert!(
            truncated.len() < 600,
            "truncated output must stay near the cap, got {} bytes",
            truncated.len()
        );

        // Multibyte UTF-8 must not be sliced mid-character.
        let mut wide = String::new();
        for _ in 0..200 {
            wide.push_str("日本語"); // 3 bytes per char
        }
        let truncated = truncate_for_error_message(&wide);
        assert!(
            truncated.is_char_boundary(truncated.len()),
            "truncation must land on a char boundary"
        );
    }

    #[test]
    fn gateway_upstream_error_internal_uses_502() {
        // Local failures (couldn't even reach upstream) are 502 — distinct
        // from a parsed-from-upstream 5xx, but converging on the same code
        // is fine because both indicate "Claudette gateway can't satisfy
        // this request right now".
        let err = GatewayUpstreamError::internal("could not bind socket");
        assert_eq!(err.status, 502);
        assert_eq!(err.message, "could not bind socket");
    }

    #[test]
    fn gateway_upstream_error_promotes_5xx_context_overflow_to_400() {
        // Some upstreams classify "tokens to keep > context length" as HTTP
        // 500. Without the message-text demotion, the SDK retries this with
        // exponential backoff and the user sees a 2-3 minute spinner. With
        // it, the request fails fast at 400.
        let body = serde_json::json!({
            "error": {
                "message": "The number of tokens to keep from the initial \
                    prompt is greater than the context length. Try to load \
                    the model with a larger context length, or provide a \
                    shorter input",
                "type": "internal_error",
            }
        })
        .to_string();
        let err = GatewayUpstreamError::from_upstream(500, &body);
        assert_eq!(
            err.status, 400,
            "5xx with context-overflow message must demote to 400 so the \
             SDK does not retry it"
        );
        assert!(err.message.contains("larger context length"));
    }

    #[test]
    fn gateway_upstream_error_keeps_unknown_5xx_at_502() {
        // A 5xx with a generic message (transient outage) must NOT be
        // demoted — that case really should be retried.
        let body = serde_json::json!({
            "error": {"message": "internal server error", "type": "server_error"}
        })
        .to_string();
        let err = GatewayUpstreamError::from_upstream(500, &body);
        assert_eq!(err.status, 502);
        assert_eq!(err.message, "internal server error");
    }

    #[test]
    fn upstream_message_permanent_failure_classifier_recognises_known_phrases() {
        let cases: &[(&str, bool)] = &[
            ("tokens to keep from the initial prompt", true),
            ("greater than the context length", true),
            ("This exceeds the maximum context window", true),
            ("Model is not loaded", true),
            ("model not found", true),
            ("Input is too long", true),
            ("rate limit exceeded, retry after 30s", false),
            ("upstream timed out", false),
            ("internal server error", false),
        ];
        for (msg, expected) in cases {
            assert_eq!(
                upstream_message_is_permanent_failure(msg),
                *expected,
                "classifier disagreed on: {msg:?}"
            );
        }
    }

    #[test]
    fn preflight_context_window_check_rejects_obvious_overflow() {
        // 4096-token loaded context, ~12k bytes of JSON ≈ 3000 approx
        // tokens fits comfortably. Bump to 60k bytes ≈ 15k approx tokens
        // and we trip the 90% gate (3686-token ceiling).
        let mut backend = AgentBackendConfig::builtin_openai_api();
        backend.discovered_models = vec![AgentBackendModel {
            id: "qwen3.6-35b-a3b-ud-mlx".to_string(),
            label: "qwen3.6-35b-a3b-ud-mlx".to_string(),
            context_window_tokens: 4096,
            discovered: true,
        }];

        // Small request → passes pre-flight.
        let small = json!({
            "model": "qwen3.6-35b-a3b-ud-mlx",
            "input": "ping",
        });
        assert!(
            preflight_context_window_check(&backend, "qwen3.6-35b-a3b-ud-mlx", &small).is_none()
        );

        // Big request → trips pre-flight with a clear message and 400.
        let huge_input = "x".repeat(80_000); // ~20k approx tokens
        let big = json!({
            "model": "qwen3.6-35b-a3b-ud-mlx",
            "input": huge_input,
        });
        let err = preflight_context_window_check(&backend, "qwen3.6-35b-a3b-ud-mlx", &big)
            .expect("oversized request must trip pre-flight");
        assert_eq!(err.status, 400);
        assert!(
            err.message.contains("4096"),
            "error must cite the loaded context size, got: {}",
            err.message
        );
        assert!(err.message.contains(&backend.label));
    }

    #[test]
    fn preflight_context_window_check_skips_when_window_unknown() {
        // Manual-only model with no discovered context size → no gate
        // (we don't second-guess the user's manual entry).
        let mut backend = AgentBackendConfig::builtin_openai_api();
        backend.discovered_models.clear();
        backend.manual_models = vec![AgentBackendModel {
            id: "custom-model".to_string(),
            label: "custom-model".to_string(),
            context_window_tokens: 0,
            discovered: false,
        }];
        let req = json!({"model": "custom-model", "input": "x".repeat(100_000)});
        assert!(preflight_context_window_check(&backend, "custom-model", &req).is_none());
    }

    #[test]
    fn normalize_backend_resets_stale_experimental_codex_label_for_legacy_id() {
        let mut legacy = AgentBackendConfig::builtin_codex_native();
        legacy.id = LEGACY_NATIVE_CODEX_BACKEND_ID.to_string();
        legacy.label = "Experimental Codex".to_string();
        let normalized = normalize_backend(legacy);
        assert_eq!(normalized.id, NATIVE_CODEX_BACKEND_ID);
        assert_eq!(normalized.label, "Codex");
    }

    #[test]
    fn normalize_backend_resets_stale_experimental_codex_label_for_canonical_id() {
        let mut stale = AgentBackendConfig::builtin_codex_native();
        stale.label = "Experimental Codex".to_string();
        let normalized = normalize_backend(stale);
        assert_eq!(normalized.id, NATIVE_CODEX_BACKEND_ID);
        assert_eq!(normalized.label, "Codex");
    }

    #[test]
    fn apply_discovered_models_clears_manual_for_ollama_card() {
        // Auto-detected backends (Ollama, Codex, Antigravity)
        // replace manual entries on a successful discovery pass so the
        // picker mirrors the server's live model list.
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.manual_models = vec![AgentBackendModel {
            id: "stale-manual".to_string(),
            label: "Stale".to_string(),
            context_window_tokens: 8_000,
            discovered: false,
        }];
        let discovered = vec![AgentBackendModel {
            id: "llama3".to_string(),
            label: "Llama 3".to_string(),
            context_window_tokens: 128_000,
            discovered: true,
        }];
        apply_discovered_models(&mut ollama, discovered);
        assert!(
            ollama.manual_models.is_empty(),
            "Ollama refresh replaces manual entries with the discovered list"
        );
    }

    #[test]
    fn build_codex_app_server_runtime_uses_empty_env() {
        let backend = AgentBackendConfig::builtin_codex_native();
        let runtime = build_codex_app_server_runtime(&backend, Some("gpt-5.4"));
        assert_eq!(runtime.harness, AgentBackendRuntimeHarness::CodexAppServer);
        assert!(runtime.env.is_empty());
        assert!(!runtime.hash.is_empty());
    }

    #[test]
    fn build_antigravity_acp_runtime_uses_empty_env() {
        let backend = AgentBackendConfig::builtin_antigravity();
        let runtime =
            super::runtime_dispatch::build_antigravity_acp_runtime(&backend, Some("gemini-4-neon"));
        assert_eq!(runtime.harness, AgentBackendRuntimeHarness::AntigravityAcp);
        assert!(runtime.env.is_empty());
        assert!(!runtime.hash.is_empty());
    }

    #[test]
    fn build_claude_code_direct_runtime_for_ollama_sets_attribution_off() {
        let backend = AgentBackendConfig::builtin_ollama();
        let runtime = build_claude_code_direct_runtime(&backend, Some("llama3"), None);
        assert_eq!(runtime.harness, AgentBackendRuntimeHarness::ClaudeCode);
        let env: HashMap<_, _> = runtime
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            env.get("ANTHROPIC_BASE_URL"),
            Some(&"http://localhost:11434")
        );
        assert_eq!(env.get("CLAUDE_CODE_ATTRIBUTION_HEADER"), Some(&"0"));
        // Ollama path scrubs the API key to empty (Ollama doesn't bill).
        assert_eq!(env.get("ANTHROPIC_API_KEY"), Some(&""));
    }
}
