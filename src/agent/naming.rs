use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::agent_backend::{
    AgentBackendConfig, AgentBackendKind, AgentBackendModel, AgentBackendRuntime,
    AgentBackendRuntimeHarness,
};
use crate::env::WorkspaceEnv;
use crate::process::{sanitize_claude_subprocess_env, sanitize_codex_subprocess_env};

use super::acp::{AcpDialect, AcpPermissionLevel, AcpSession, AcpSessionOptions};
use super::antigravity_acp::{
    agy_uses_api_key, apply_antigravity_acp_env, parse_antigravity_turn_failure_notice,
};
use super::binary::{resolve_agy_path, resolve_claude_path, resolve_codex_path};
use super::process::{AgentEvent, stop_agent_graceful};
use super::types::{ContentBlock, Delta, InnerStreamEvent, StreamEvent};

const CLAUDE_PROJECT_PATH_MAX: usize = 200;
const NAMING_TIMEOUT: Duration = Duration::from_secs(45);

/// Prefix for per-backend workspace naming model overrides in `app_settings`.
pub const WORKSPACE_NAMING_MODEL_SETTING_PREFIX: &str = "workspace_naming_model:";

/// Default model alias used for Claude Code naming when no override is set.
pub const DEFAULT_CLAUDE_NAMING_MODEL: &str = "haiku";

/// Return the `app_settings` key storing the naming model override for `backend_id`.
pub fn workspace_naming_model_setting_key(backend_id: &str) -> String {
    format!("{WORKSPACE_NAMING_MODEL_SETTING_PREFIX}{backend_id}")
}

/// Resolved execution target for background workspace and session naming.
#[derive(Debug, Clone)]
pub struct NamingTarget {
    pub runtime: AgentBackendRuntime,
    pub model: Option<String>,
}

impl Default for NamingTarget {
    fn default() -> Self {
        Self {
            runtime: AgentBackendRuntime::default(),
            model: Some(DEFAULT_CLAUDE_NAMING_MODEL.to_string()),
        }
    }
}

/// Resolve which model should be used for workspace/session naming for a given
/// backend/model group.
///
/// Honors an explicit user setting first; otherwise delegates to
/// [`default_auto_naming_model`] so each model group uses an appropriate
/// lightweight model from its own provider rather than requiring Claude Haiku.
pub fn resolve_naming_model(
    backend: &AgentBackendConfig,
    configured_model: Option<&str>,
    session_model: Option<&str>,
) -> Option<String> {
    if let Some(model) = non_empty(configured_model) {
        return Some(model.to_string());
    }
    default_auto_naming_model(backend, session_model)
}

/// Pick the automatic (default) naming model for a backend/model group when
/// the user has not configured an explicit override.
pub fn default_auto_naming_model(
    backend: &AgentBackendConfig,
    session_model: Option<&str>,
) -> Option<String> {
    match backend.kind {
        AgentBackendKind::Anthropic => Some(DEFAULT_CLAUDE_NAMING_MODEL.to_string()),
        AgentBackendKind::Ollama => {
            // Keep the active local model hot in VRAM rather than triggering a
            // model swap just to generate a short title.
            non_empty(session_model)
                .or_else(|| non_empty(backend.default_model.as_deref()))
                .map(str::to_string)
                .or_else(|| {
                    available_naming_candidates(backend)
                        .first()
                        .map(|m| m.id.clone())
                })
        }
        AgentBackendKind::CodexNative | AgentBackendKind::CodexSubscription => {
            let candidates = available_naming_candidates(backend);
            const TIERS: &[&[&str]] = &[
                &["luna"],
                &["nano"],
                &["mini"],
                &["spark"],
                &["flash", "lite", "small"],
            ];
            pick_small_model(&candidates, TIERS, true)
                .or_else(|| pick_small_model(&candidates, TIERS, false))
                .or_else(|| {
                    non_empty(session_model)
                        .or_else(|| non_empty(backend.default_model.as_deref()))
                        .map(str::to_string)
                })
                .or_else(|| candidates.first().map(|m| m.id.clone()))
        }
        AgentBackendKind::Antigravity => {
            let candidates = available_naming_candidates(backend);
            const TIERS: &[&[&str]] = &[
                &["flash-lite", "flash"],
                &["carbon", "argon"],
                &["haiku", "nano", "mini", "lite", "small"],
            ];
            pick_small_model(&candidates, TIERS, true)
                .or_else(|| {
                    non_empty(session_model)
                        .or_else(|| non_empty(backend.default_model.as_deref()))
                        .map(str::to_string)
                })
                .or_else(|| candidates.first().map(|m| m.id.clone()))
        }
        AgentBackendKind::OpenAiApi
        | AgentBackendKind::CustomAnthropic
        | AgentBackendKind::CustomOpenAi
        | AgentBackendKind::CustomAcp => {
            let candidates = available_naming_candidates(backend);
            const TIERS: &[&[&str]] = &[
                &["haiku"],
                &["flash-lite", "flash"],
                &["luna", "nano", "mini", "spark"],
                &["lite", "small"],
            ];
            pick_small_model(&candidates, TIERS, true)
                .or_else(|| {
                    non_empty(session_model)
                        .or_else(|| non_empty(backend.default_model.as_deref()))
                        .map(str::to_string)
                })
                .or_else(|| candidates.first().map(|m| m.id.clone()))
        }
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn available_naming_candidates(backend: &AgentBackendConfig) -> Vec<&AgentBackendModel> {
    let source: Vec<&AgentBackendModel> = if !backend.discovered_models.is_empty() {
        let mut list: Vec<&AgentBackendModel> = backend.discovered_models.iter().collect();
        if backend.kind == AgentBackendKind::OpenAiApi {
            for manual in &backend.manual_models {
                if !list.iter().any(|m| m.id == manual.id) {
                    list.push(manual);
                }
            }
        }
        list
    } else {
        backend.manual_models.iter().collect()
    };

    if backend.hidden_models.is_empty() {
        return source;
    }
    let visible: Vec<&AgentBackendModel> = source
        .iter()
        .copied()
        .filter(|m| !backend.hidden_models.contains(&m.id))
        .collect();
    if visible.is_empty() { source } else { visible }
}

fn is_non_chat_or_specialized_model(lower_id: &str) -> bool {
    const EXCLUDED: &[&str] = &[
        "audio",
        "tts",
        "realtime",
        "transcribe",
        "embed",
        "whisper",
        "dall-e",
        "image",
        "moderation",
        "orchestrator",
        "vision-preview",
    ];
    EXCLUDED.iter().any(|token| lower_id.contains(token))
}

fn model_has_token(lower_id: &str, token: &str) -> bool {
    if token.contains('-') {
        return lower_id.contains(token);
    }
    lower_id
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == token)
}

fn extract_version_numbers(id: &str) -> Vec<u32> {
    let mut nums = Vec::new();
    let mut current: Option<u32> = None;
    for c in id.chars() {
        if let Some(d) = c.to_digit(10) {
            current = Some(current.unwrap_or(0).saturating_mul(10).saturating_add(d));
        } else if let Some(n) = current.take() {
            nums.push(n);
            // Only the leading model version (e.g. 6.2, 5.4, 3.8) matters;
            // trailing date stamps like 20250514 shouldn't dominate.
            if nums.len() >= 3 {
                break;
            }
        }
    }
    if let Some(n) = current
        && nums.len() < 3
    {
        nums.push(n);
    }
    nums
}

fn pick_small_model(
    candidates: &[&AgentBackendModel],
    tiers: &[&[&str]],
    exclude_cloud: bool,
) -> Option<String> {
    for tier in tiers {
        let mut best: Option<(&AgentBackendModel, Vec<u32>)> = None;
        for &model in candidates {
            let lower = model.id.to_ascii_lowercase();
            if exclude_cloud && lower.contains(":cloud") {
                continue;
            }
            if is_non_chat_or_specialized_model(&lower) {
                continue;
            }
            if !tier.iter().any(|token| model_has_token(&lower, token)) {
                continue;
            }
            let version = extract_version_numbers(&lower);
            let replace = match &best {
                None => true,
                Some((_, best_ver)) => version > *best_ver,
            };
            if replace {
                best = Some((model, version));
            }
        }
        if let Some((model, _)) = best {
            return Some(model.id.clone());
        }
    }
    None
}

/// Sanitize a string into a valid git branch slug: lowercase ASCII
/// alphanumeric + hyphens, no leading/trailing hyphens, max `max_len` chars.
pub fn sanitize_branch_name(raw: &str, max_len: usize) -> String {
    let slug: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();

    // Collapse consecutive hyphens.
    let mut collapsed = String::with_capacity(slug.len());
    let mut prev_hyphen = false;
    for c in slug.chars() {
        if c == '-' {
            if !prev_hyphen {
                collapsed.push(c);
            }
            prev_hyphen = true;
        } else {
            collapsed.push(c);
            prev_hyphen = false;
        }
    }

    // Trim leading/trailing hyphens, truncate.
    let trimmed = collapsed.trim_matches('-');
    if trimmed.len() <= max_len {
        return trimmed.to_string();
    }
    // Truncate at `max_len` and drop any trailing hyphens introduced by the cut.
    let truncated = &trimmed[..max_len];
    truncated.trim_end_matches('-').to_string()
}

fn sanitize_claude_project_path(path: &str) -> String {
    let sanitized: String = path
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if sanitized.len() <= CLAUDE_PROJECT_PATH_MAX {
        return sanitized;
    }
    let mut hash: u64 = 5381;
    for b in path.bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(u64::from(b));
    }
    // The masked hash is 31 bits, formatted as up to 8 lowercase hex digits;
    // with the joining `-` that's a 9-char suffix. Reserve room so the final
    // string honors the documented cap (otherwise long paths produce up to
    // CLAUDE_PROJECT_PATH_MAX + 9 chars and the constant becomes a lie).
    const SUFFIX_RESERVED: usize = 9;
    let prefix_max = CLAUDE_PROJECT_PATH_MAX.saturating_sub(SUFFIX_RESERVED);
    format!("{}-{:x}", &sanitized[..prefix_max], hash & 0x7fff_ffff)
}

fn claude_config_home_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return Ok(PathBuf::from(dir));
    }
    dirs::home_dir()
        .map(|home| home.join(".claude"))
        .ok_or_else(|| "No home directory found for Claude config".to_string())
}

/// Persist a Claude Code custom title for a session transcript.
///
/// Claude Code's Remote Control bridge treats custom titles as explicit and
/// stops its count-based web title derivation. Claudette uses this to keep
/// the remote session title aligned with the local chat instead of letting the
/// web UI retitle on later mixed local/remote turns.
pub fn persist_claude_custom_title(
    worktree_path: &str,
    session_id: &str,
    title: &str,
) -> Result<(), String> {
    persist_claude_custom_title_in(&claude_config_home_dir()?, worktree_path, session_id, title)
}

/// Use the running account's configuration directory without changing the
/// environment of other sessions or falling back to the system login.
pub fn persist_claude_custom_title_in(
    config_dir: &Path,
    worktree_path: &str,
    session_id: &str,
    title: &str,
) -> Result<(), String> {
    if session_id.is_empty() || session_id.contains(['/', '\\', ':', '\0']) {
        return Err("Invalid Claude session id".into());
    }
    let path = config_dir
        .join("projects")
        .join(sanitize_claude_project_path(worktree_path))
        .join(format!("{session_id}.jsonl"));
    persist_claude_custom_title_at_path(&path, session_id, title)
}

fn persist_claude_custom_title_at_path(
    path: &Path,
    session_id: &str,
    title: &str,
) -> Result<(), String> {
    let title = title.trim();
    if title.is_empty() || session_id.trim().is_empty() {
        return Ok(());
    }
    if !path.exists() {
        return Ok(());
    }
    if transcript_has_custom_title(path, session_id)? {
        return Ok(());
    }
    let entry = serde_json::json!({
        "type": "custom-title",
        "customTitle": title,
        "sessionId": session_id,
    });
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|e| format!("Failed to open Claude transcript {}: {e}", path.display()))?;
    writeln!(file, "{entry}").map_err(|e| {
        format!(
            "Failed to write Claude custom title {}: {e}",
            path.display()
        )
    })
}

fn transcript_has_custom_title(path: &Path, session_id: &str) -> Result<bool, String> {
    let contents = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read Claude transcript {}: {e}", path.display()))?;
    for line in contents.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("type").and_then(|v| v.as_str()) == Some("custom-title")
            && value.get("sessionId").and_then(|v| v.as_str()) == Some(session_id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Generate a short branch name slug from the user's first prompt using the
/// configured [`NamingTarget`] (harness + model for the session's model group).
/// Returns a sanitized branch slug (e.g. `fix-login-timeout`).
pub async fn generate_branch_name_with_target(
    prompt_text: &str,
    worktree_path: &str,
    branch_rename_preferences: Option<&str>,
    ws_env: Option<&WorkspaceEnv>,
    target: &NamingTarget,
) -> Result<String, String> {
    // Truncate prompt to keep the naming call fast and cheap.
    let truncated: String = prompt_text.chars().take(200).collect();

    let user_message = format!(
        "Generate a short git branch name slug for the following task. \
         Output ONLY the slug — no explanation, no markdown, no quotes. \
         Lowercase letters, numbers, and hyphens only. Max 30 chars.\n\n\
         Task: {truncated}"
    );
    let mut system_prompt =
        "You are a branch name generator. Output ONLY a slug. Never answer the task itself."
            .to_string();
    if let Some(prefs) = branch_rename_preferences {
        let prefs_truncated: String = prefs.chars().take(500).collect();
        system_prompt.push_str(&format!(
            "\n\nThe user has provided the following branch naming preferences. \
             Prioritize these over your default behavior:\n{prefs_truncated}"
        ));
    }

    let raw = run_naming_prompt(
        target,
        &system_prompt,
        &user_message,
        worktree_path,
        ws_env,
        "branch name",
    )
    .await?;
    let slug = extract_branch_slug(&raw, 30);
    if slug.is_empty() {
        return Err(format!(
            "Naming model returned empty or unsanitizable branch slug: {raw:?}"
        ));
    }
    Ok(slug)
}

/// Generate a short, human-readable name for a chat session based on the
/// user's first prompt using the configured [`NamingTarget`]. Output is meant
/// for display in a tab, e.g. "Auth flow refactor". 3–6 words, title-case
/// friendly, no slug formatting.
pub async fn generate_session_name_with_target(
    prompt_text: &str,
    worktree_path: &str,
    ws_env: Option<&WorkspaceEnv>,
    target: &NamingTarget,
) -> Result<String, String> {
    let truncated: String = prompt_text.chars().take(200).collect();

    let user_message = format!(
        "Generate a short, human-readable name for this chat session based on \
         the user's first message. 3-6 words. No quotes, no markdown, no \
         trailing punctuation. Prefer nouns over verbs.\n\n\
         Message: {truncated}"
    );
    let system_prompt = "You are a chat-session namer. Output ONLY a short \
         descriptive name — never answer or complete the task itself."
        .to_string();

    let raw = run_naming_prompt(
        target,
        &system_prompt,
        &user_message,
        worktree_path,
        ws_env,
        "session name",
    )
    .await?;
    let capped = extract_session_name(&raw);
    if capped.is_empty() {
        return Err(format!("Naming model returned empty session name: {raw:?}"));
    }
    Ok(capped)
}

fn extract_branch_slug(raw: &str, max_len: usize) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```"))
        .unwrap_or("");
    let cleaned = first_line
        .trim_matches(|c: char| matches!(c, '`' | '"' | '\''))
        .trim();
    sanitize_branch_name(cleaned, max_len)
}

fn extract_session_name(raw: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```"))
        .unwrap_or("");
    let cleaned = first_line
        .trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '*'))
        .trim()
        .trim_end_matches(['.', ':', ';'])
        .trim();
    // Collapse internal whitespace (newlines/tabs/double spaces) and cap at 60 chars.
    let normalized = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    normalized.chars().take(60).collect()
}

fn build_claude_naming_args(
    model: Option<&str>,
    system_prompt: &str,
    user_message: &str,
) -> Vec<String> {
    let mut args = vec![
        "--print".to_string(),
        "--output-format".to_string(),
        "text".to_string(),
    ];
    if let Some(model) = non_empty(model) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    // `--tools` is variadic (`<tools...>`) and greedily consumes every
    // following arg until the next `--flag`. Place it *before* another
    // option so the variadic terminates after the empty-string value;
    // otherwise it eats the positional prompt and the CLI fails with
    // "Input must be provided either through stdin or as a prompt
    // argument when using --print".
    args.extend([
        "--tools".to_string(),
        String::new(),
        // Skip project + local settings so the CLI doesn't pull in
        // `.mcp.json` tool catalogs or `.claude/settings.json` overrides.
        "--setting-sources".to_string(),
        "user".to_string(),
        // Naming uses no tools, and the user's own servers would start with
        // the worktree as their cwd.
        "--strict-mcp-config".to_string(),
        // Replace the default system prompt instead of appending so the CLI
        // skips CLAUDE.md auto-discovery — user project context can exceed
        // a small model's input window, and naming doesn't need it.
        "--system-prompt".to_string(),
        system_prompt.to_string(),
        user_message.to_string(),
    ]);
    args
}

fn build_codex_naming_args(
    model: Option<&str>,
    cwd: &Path,
    output_file: Option<&Path>,
    combined_prompt: &str,
) -> Vec<String> {
    let mut args = vec![
        "exec".to_string(),
        "--ephemeral".to_string(),
        "--ignore-user-config".to_string(),
        "--ignore-rules".to_string(),
        "-s".to_string(),
        "read-only".to_string(),
        "--skip-git-repo-check".to_string(),
        "--color".to_string(),
        "never".to_string(),
        "-C".to_string(),
        cwd.to_string_lossy().into_owned(),
        "-c".to_string(),
        r#"approval_policy="never""#.to_string(),
        "-c".to_string(),
        "project_doc_max_bytes=0".to_string(),
    ];
    if let Some(model) = non_empty(model) {
        args.push("-m".to_string());
        args.push(model.to_string());
    }
    if let Some(path) = output_file {
        args.push("-o".to_string());
        args.push(path.to_string_lossy().into_owned());
    }
    args.push(combined_prompt.to_string());
    args
}

fn build_antigravity_naming_args(model: Option<&str>, combined_prompt: &str) -> Vec<String> {
    let mut args = vec![
        "--output-format".to_string(),
        "text".to_string(),
        "--disable-slash-commands".to_string(),
        "--print-timeout".to_string(),
        format!("{}s", NAMING_TIMEOUT.as_secs()),
    ];
    if let Some(model) = non_empty(model) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    // `agy` parses `--print` as taking its prompt as the flag's value; using
    // `--print=<prompt>` ensures prompts starting with `-` or other flags are
    // never misparsed.
    args.push(format!("--print={combined_prompt}"));
    args
}

async fn run_naming_prompt(
    target: &NamingTarget,
    system_prompt: &str,
    user_message: &str,
    worktree_path: &str,
    ws_env: Option<&WorkspaceEnv>,
    purpose: &str,
) -> Result<String, String> {
    // Pre-check the working directory exists — a deleted worktree would
    // otherwise surface as a misleading MISSING_CLI sentinel (see
    // [`crate::missing_cli`] module docs).
    crate::missing_cli::precheck_cwd(Path::new(worktree_path))?;

    match target.runtime.harness {
        AgentBackendRuntimeHarness::ClaudeCode => {
            run_claude_naming_prompt(
                target,
                system_prompt,
                user_message,
                worktree_path,
                ws_env,
                purpose,
            )
            .await
        }
        AgentBackendRuntimeHarness::CodexAppServer => {
            let combined = format!("{system_prompt}\n\n{user_message}");
            run_codex_naming_prompt(target, &combined, ws_env, purpose).await
        }
        AgentBackendRuntimeHarness::AntigravityAcp => {
            let combined = format!("{system_prompt}\n\n{user_message}");
            run_antigravity_naming_prompt(target, &combined, ws_env, purpose).await
        }
        AgentBackendRuntimeHarness::Acp => {
            let combined = format!("{system_prompt}\n\n{user_message}");
            run_acp_naming_prompt(target, &combined, worktree_path, ws_env, purpose).await
        }
    }
}

async fn run_claude_naming_prompt(
    target: &NamingTarget,
    system_prompt: &str,
    user_message: &str,
    worktree_path: &str,
    ws_env: Option<&WorkspaceEnv>,
    purpose: &str,
) -> Result<String, String> {
    let claude_path = resolve_claude_path().await;
    let mut cmd = crate::process::command(&claude_path);
    // The process helper applies CREATE_NO_WINDOW so the background
    // `claude --print` spawn cannot flash a cmd.exe window in release builds.
    cmd.kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .env("PATH", crate::env::enriched_path())
        .current_dir(worktree_path);
    let mut args = build_claude_naming_args(target.model.as_deref(), system_prompt, user_message);
    if crate::code_trust::trust_at(Path::new(worktree_path)).is_untrusted() {
        let plugins = crate::code_trust::agent::claude_plugins(&target.runtime, None)?;
        args = crate::code_trust::agent::without_plugins(args, plugins)?;
    }
    cmd.args(args);

    sanitize_claude_subprocess_env(&mut cmd);

    if let Some(env) = ws_env {
        env.apply(&mut cmd);
    }
    target.runtime.apply_to_command(&mut cmd);
    if !target.runtime.env.is_empty()
        && let Some(model) = non_empty(target.model.as_deref())
    {
        // Register the naming model with Claude CLI when routing through an
        // alternative Claude-compatible backend (Ollama, OpenAI API, custom).
        cmd.env("ANTHROPIC_CUSTOM_MODEL_OPTION", model);
        cmd.env("ANTHROPIC_CUSTOM_MODEL_OPTION_NAME", model);
    }
    super::model_aliases::apply_pinned_model_aliases(&mut cmd, !target.runtime.env.is_empty());

    let output = tokio::time::timeout(NAMING_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            format!(
                "Claude {purpose} call timed out after {}s",
                NAMING_TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| {
            crate::missing_cli::map_spawn_err(&e, "claude", || {
                format!("Failed to spawn claude at {claude_path:?} for {purpose}: {e}")
            })
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Claude {purpose} call failed: {stderr}"));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn run_codex_naming_prompt(
    target: &NamingTarget,
    combined_prompt: &str,
    ws_env: Option<&WorkspaceEnv>,
    purpose: &str,
) -> Result<String, String> {
    let codex_path = resolve_codex_path().await;
    let temp_output = tempfile::NamedTempFile::new().ok();
    let output_path = temp_output.as_ref().map(|f| f.path().to_path_buf());
    let temp_cwd = std::env::temp_dir();

    let mut cmd = crate::process::command(&codex_path);
    cmd.kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .env("PATH", crate::env::enriched_path())
        .current_dir(&temp_cwd);
    cmd.args(build_codex_naming_args(
        target.model.as_deref(),
        &temp_cwd,
        output_path.as_deref(),
        combined_prompt,
    ));

    sanitize_codex_subprocess_env(&mut cmd);
    if let Some(env) = ws_env {
        env.apply(&mut cmd);
    }

    let output = tokio::time::timeout(NAMING_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            format!(
                "Codex {purpose} call timed out after {}s",
                NAMING_TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| {
            crate::missing_cli::map_spawn_err(&e, "codex", || {
                format!("Failed to spawn codex at {codex_path:?} for {purpose}: {e}")
            })
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Codex {purpose} call failed: {stderr}"));
    }

    if let Some(path) = output_path
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn run_antigravity_naming_prompt(
    target: &NamingTarget,
    combined_prompt: &str,
    ws_env: Option<&WorkspaceEnv>,
    purpose: &str,
) -> Result<String, String> {
    let agy_path = resolve_agy_path().await;
    let temp_cwd = std::env::temp_dir();

    let mut cmd = crate::process::command(&agy_path);
    cmd.kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .env("PATH", crate::env::enriched_path())
        .current_dir(&temp_cwd);
    cmd.args(build_antigravity_naming_args(
        target.model.as_deref(),
        combined_prompt,
    ));

    apply_antigravity_acp_env(&mut cmd, agy_uses_api_key(dirs::home_dir().as_deref()));
    if let Some(env) = ws_env {
        env.apply(&mut cmd);
    }

    let output = tokio::time::timeout(NAMING_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            format!(
                "Antigravity {purpose} call timed out after {}s",
                NAMING_TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| {
            crate::missing_cli::map_spawn_err(&e, "agy", || {
                format!("Failed to spawn agy at {agy_path:?} for {purpose}: {e}")
            })
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(format!("Antigravity {purpose} call failed: {detail}"));
    }

    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if let Some(notice) = parse_antigravity_turn_failure_notice(&raw) {
        return Err(format!("Antigravity {purpose} call failed: {notice}"));
    }
    Ok(raw)
}

async fn run_acp_naming_prompt(
    target: &NamingTarget,
    combined_prompt: &str,
    worktree_path: &str,
    ws_env: Option<&WorkspaceEnv>,
    purpose: &str,
) -> Result<String, String> {
    let command = target
        .runtime
        .acp_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("ACP {purpose} call missing command"))?;

    let session = AcpSession::start_with_options(
        Path::new(worktree_path),
        env!("CARGO_PKG_VERSION"),
        AcpSessionOptions {
            program: Some(PathBuf::from(command)),
            args: target.runtime.acp_args.clone(),
            dialect: AcpDialect::Generic,
            agent_label: target.runtime.acp_label.clone(),
            model: target.model.clone(),
            permission_level: AcpPermissionLevel::Readonly,
            workspace_env: ws_env.cloned(),
            ..Default::default()
        },
    )
    .await?;

    let pid = session.pid();
    let result = tokio::time::timeout(NAMING_TIMEOUT, async {
        let mut handle = session.send_turn(combined_prompt, &[]).await?;
        let mut streamed = String::new();
        let mut final_text = String::new();
        while let Some(event) = handle.event_rx.recv().await {
            match event {
                AgentEvent::Stream(StreamEvent::Stream {
                    event:
                        InnerStreamEvent::ContentBlockDelta {
                            delta: Delta::Text { text },
                            ..
                        },
                }) => {
                    streamed.push_str(&text);
                }
                AgentEvent::Stream(StreamEvent::Assistant { message, .. }) => {
                    for block in message.content {
                        if let ContentBlock::Text { text } = block {
                            final_text.push_str(&text);
                        }
                    }
                }
                AgentEvent::Stream(StreamEvent::Result {
                    subtype,
                    is_error,
                    result,
                    ..
                }) => {
                    if is_error == Some(true) || subtype == "error" {
                        return Err(format!(
                            "ACP {purpose} call failed: {}",
                            result.unwrap_or_else(|| "unknown error".to_string())
                        ));
                    }
                    if final_text.trim().is_empty()
                        && let Some(text) = result
                    {
                        final_text = text;
                    }
                    break;
                }
                AgentEvent::ProcessExited(_) => break,
                _ => {}
            }
        }
        let text = if !final_text.trim().is_empty() {
            final_text
        } else {
            streamed
        };
        Ok(text.trim().to_string())
    })
    .await;

    let _ = stop_agent_graceful(pid).await;
    result.map_err(|_| {
        format!(
            "ACP {purpose} call timed out after {}s",
            NAMING_TIMEOUT.as_secs()
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_simple_slug() {
        assert_eq!(sanitize_branch_name("fix-login-bug", 40), "fix-login-bug");
    }

    #[test]
    fn test_sanitize_uppercase_and_spaces() {
        assert_eq!(
            sanitize_branch_name("Fix Login Timeout", 40),
            "fix-login-timeout"
        );
    }

    #[test]
    fn test_sanitize_special_characters() {
        assert_eq!(
            sanitize_branch_name("add CSV export!!", 40),
            "add-csv-export"
        );
    }

    #[test]
    fn test_sanitize_consecutive_hyphens() {
        assert_eq!(
            sanitize_branch_name("fix---multiple---hyphens", 40),
            "fix-multiple-hyphens"
        );
    }

    #[test]
    fn test_sanitize_leading_trailing_hyphens() {
        assert_eq!(
            sanitize_branch_name("--leading-and-trailing--", 40),
            "leading-and-trailing"
        );
    }

    #[test]
    fn test_sanitize_truncation() {
        let long_input = "this-is-a-very-long-branch-name-that-exceeds-the-limit";
        let result = sanitize_branch_name(long_input, 20);
        assert!(result.len() <= 20);
        assert!(!result.ends_with('-'));
    }

    #[test]
    fn test_sanitize_empty_input() {
        assert_eq!(sanitize_branch_name("", 40), "");
    }

    #[test]
    fn test_sanitize_all_special_chars() {
        assert_eq!(sanitize_branch_name("!@#$%", 40), "");
    }

    #[test]
    fn test_sanitize_preserves_numbers() {
        assert_eq!(sanitize_branch_name("fix-issue-42", 40), "fix-issue-42");
    }

    #[test]
    fn test_sanitize_claude_project_path_matches_claude_layout() {
        assert_eq!(
            sanitize_claude_project_path("/Users/james/claudette-workspaces/repo-name"),
            "-Users-james-claudette-workspaces-repo-name"
        );
    }

    #[test]
    fn test_sanitize_claude_project_path_honors_max_with_hash_suffix() {
        // Long path that triggers the hash branch — output must include the
        // hash AND stay within CLAUDE_PROJECT_PATH_MAX (200). Before the
        // SUFFIX_RESERVED fix the result was up to 209 chars.
        let long_path = format!("/Users/{}", "a".repeat(300));
        let sanitized = sanitize_claude_project_path(&long_path);
        assert!(
            sanitized.len() <= CLAUDE_PROJECT_PATH_MAX,
            "expected sanitized len {} <= {}",
            sanitized.len(),
            CLAUDE_PROJECT_PATH_MAX,
        );
        // Hash suffix is `-` + up to 8 hex chars; verify the format actually
        // appended one (otherwise a regression that drops the suffix would
        // pass the length assertion above by accident).
        let last_dash = sanitized.rfind('-').unwrap();
        let suffix = &sanitized[last_dash + 1..];
        assert!(!suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn remote_title_only_updates_the_running_accounts_transcript() {
        let temp = tempfile::tempdir().unwrap();
        let account = temp.path().join("isolated");
        let project = account
            .join("projects")
            .join(sanitize_claude_project_path("/test"));
        std::fs::create_dir_all(&project).unwrap();
        let path = project.join("session-1.jsonl");
        std::fs::write(&path, b"").unwrap();
        persist_claude_custom_title_in(&account, "/test", "session-1", "Example").unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("Example"));
        assert!(persist_claude_custom_title_in(&account, "/test", "../other", "Oops").is_err());
    }

    #[test]
    fn test_persist_claude_custom_title_does_not_create_missing_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("missing.jsonl");

        persist_claude_custom_title_at_path(&transcript, "session-1", "Pinned Title").unwrap();

        assert!(!transcript.exists());
    }

    #[test]
    fn test_persist_claude_custom_title_appends_to_existing_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("session-1.jsonl");
        std::fs::write(
            &transcript,
            r#"{"type":"summary","summary":"existing transcript"}"#,
        )
        .unwrap();

        persist_claude_custom_title_at_path(&transcript, "session-1", "Pinned Title").unwrap();

        let contents = std::fs::read_to_string(transcript).unwrap();
        assert!(contents.contains(r#""type":"custom-title""#));
        assert!(contents.contains(r#""customTitle":"Pinned Title""#));
        assert!(contents.contains(r#""sessionId":"session-1""#));
    }

    #[test]
    fn test_persist_claude_custom_title_keeps_first_title() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("session-1.jsonl");
        std::fs::write(
            &transcript,
            r#"{"type":"custom-title","customTitle":"First Title","sessionId":"session-1"}"#,
        )
        .unwrap();

        persist_claude_custom_title_at_path(&transcript, "session-1", "Second Title").unwrap();

        let contents = std::fs::read_to_string(transcript).unwrap();
        assert!(contents.contains(r#""customTitle":"First Title""#));
        assert!(!contents.contains(r#""customTitle":"Second Title""#));
    }

    fn model(id: &str) -> AgentBackendModel {
        AgentBackendModel {
            id: id.to_string(),
            label: id.to_string(),
            context_window_tokens: 128_000,
            discovered: true,
        }
    }

    #[test]
    fn resolve_naming_model_honors_explicit_override_for_any_group() {
        let anthropic = AgentBackendConfig::builtin_anthropic();
        assert_eq!(
            resolve_naming_model(&anthropic, Some("sonnet"), Some("opus")).as_deref(),
            Some("sonnet")
        );
        let codex = AgentBackendConfig::builtin_codex_native();
        assert_eq!(
            resolve_naming_model(&codex, Some("gpt-6.2-sol"), Some("gpt-6.3-astra")).as_deref(),
            Some("gpt-6.2-sol")
        );
        let agy = AgentBackendConfig::builtin_antigravity();
        assert_eq!(
            resolve_naming_model(&agy, Some("gemini-4-neon"), Some("gemini-4-neon")).as_deref(),
            Some("gemini-4-neon")
        );
        // Blank/whitespace override falls back to auto.
        assert_eq!(
            resolve_naming_model(&anthropic, Some("   "), Some("opus")).as_deref(),
            Some("haiku")
        );
    }

    #[test]
    fn default_auto_naming_model_for_anthropic_uses_haiku() {
        let anthropic = AgentBackendConfig::builtin_anthropic();
        assert_eq!(
            default_auto_naming_model(&anthropic, Some("opus")).as_deref(),
            Some("haiku")
        );
    }

    #[test]
    fn default_auto_naming_model_for_codex_picks_newest_small_native_model() {
        // Seeded fallback includes gpt-6-luna.
        let seeded = AgentBackendConfig::builtin_codex_native();
        assert_eq!(
            default_auto_naming_model(&seeded, Some("gpt-6.2-sol")).as_deref(),
            Some("gpt-6-luna")
        );

        // Discovered list sorted alphabetically puts gpt-5.6-luna before gpt-6-luna
        // and includes `:cloud` flash models — must pick gpt-6-luna.
        let mut discovered = AgentBackendConfig::builtin_codex_native();
        discovered.discovered_models = vec![
            model("deepseek-v4.1-flash:cloud"),
            model("glm-5.3-flash:cloud"),
            model("gpt-5.6-luna"),
            model("gpt-6-luna"),
            model("gpt-6.2-sol"),
        ];
        assert_eq!(
            default_auto_naming_model(&discovered, Some("gpt-6.2-sol")).as_deref(),
            Some("gpt-6-luna")
        );

        // Older account with mini / spark models.
        let mut mini_catalog = AgentBackendConfig::builtin_codex_native();
        mini_catalog.discovered_models = vec![
            model("gpt-5.3-codex"),
            model("gpt-5.3-codex-spark"),
            model("gpt-5.4-mini"),
            model("gpt-4o-mini"),
        ];
        assert_eq!(
            default_auto_naming_model(&mini_catalog, Some("gpt-5.3-codex")).as_deref(),
            Some("gpt-5.4-mini")
        );

        // No small model at all -> falls back to session model, never Claude Haiku.
        let mut large_only = AgentBackendConfig::builtin_codex_native();
        large_only.discovered_models = vec![model("gpt-6.2-sol"), model("gpt-6.3-astra")];
        assert_eq!(
            default_auto_naming_model(&large_only, Some("gpt-6.3-astra")).as_deref(),
            Some("gpt-6.3-astra")
        );
    }

    #[test]
    fn default_auto_naming_model_for_antigravity_picks_flash_or_carbon() {
        // Seeded fallback includes gemini-3.8-flash.
        let seeded = AgentBackendConfig::builtin_antigravity();
        assert_eq!(
            default_auto_naming_model(&seeded, Some("gemini-4-neon")).as_deref(),
            Some("gemini-3.8-flash")
        );

        // Live agy models listing (no flash, has carbon + orchestrator-argon).
        let mut live = AgentBackendConfig::builtin_antigravity();
        live.discovered_models = vec![
            model("gemini-4-neon"),
            model("gemini-4-carbon"),
            model("gemini-4-hydrogen"),
            model("gemini-pro-orchestrator-argon"),
            model("claude-opus-5-5"),
        ];
        assert_eq!(
            default_auto_naming_model(&live, Some("gemini-4-neon")).as_deref(),
            Some("gemini-4-carbon")
        );
    }

    #[test]
    fn default_auto_naming_model_for_ollama_keeps_session_model() {
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.discovered_models = vec![model("llama3.2:1b-mini"), model("qwen3:32b")];
        assert_eq!(
            default_auto_naming_model(&ollama, Some("qwen3:32b")).as_deref(),
            Some("qwen3:32b")
        );
    }

    #[test]
    fn default_auto_naming_model_for_openai_api_skips_hidden_and_non_chat_models() {
        let mut openai = AgentBackendConfig::builtin_openai_api();
        openai.discovered_models = vec![
            model("gpt-4o-mini-audio-preview"),
            model("gpt-4o-mini-tts"),
            model("gpt-5.4-mini"),
            model("gpt-5.4"),
        ];
        assert_eq!(
            default_auto_naming_model(&openai, Some("gpt-5.4")).as_deref(),
            Some("gpt-5.4-mini")
        );

        // When user hid gpt-5.4-mini, fall back to their active model rather
        // than calling an unchecked model.
        openai.hidden_models = vec![
            "gpt-4o-mini-audio-preview".to_string(),
            "gpt-4o-mini-tts".to_string(),
            "gpt-5.4-mini".to_string(),
        ];
        assert_eq!(
            default_auto_naming_model(&openai, Some("gpt-5.4")).as_deref(),
            Some("gpt-5.4")
        );
    }

    #[test]
    fn build_cli_naming_args_preserve_required_flag_ordering() {
        let claude_args = build_claude_naming_args(Some("haiku"), "sys", "user prompt");
        let tools_idx = claude_args.iter().position(|a| a == "--tools").unwrap();
        let sources_idx = claude_args
            .iter()
            .position(|a| a == "--setting-sources")
            .unwrap();
        assert!(tools_idx + 2 == sources_idx);
        assert_eq!(claude_args[tools_idx + 1], "");
        assert!(claude_args.contains(&"--strict-mcp-config".to_string()));
        assert_eq!(claude_args.last().map(String::as_str), Some("user prompt"));

        let agy_args = build_antigravity_naming_args(Some("gemini-4-carbon"), "prompt text");
        assert!(agy_args.contains(&"--output-format".to_string()));
        assert!(agy_args.contains(&"--disable-slash-commands".to_string()));
        assert!(agy_args.contains(&"gemini-4-carbon".to_string()));
        assert_eq!(
            agy_args.last().map(String::as_str),
            Some("--print=prompt text")
        );

        let codex_args = build_codex_naming_args(
            Some("gpt-6-luna"),
            Path::new("/tmp"),
            Some(Path::new("/tmp/out.txt")),
            "prompt text",
        );
        assert_eq!(codex_args[0], "exec");
        assert!(codex_args.contains(&"--ephemeral".to_string()));
        assert!(codex_args.contains(&"--ignore-user-config".to_string()));
        assert!(codex_args.contains(&"-m".to_string()));
        assert!(codex_args.contains(&"gpt-6-luna".to_string()));
        assert!(codex_args.contains(&"-o".to_string()));
        assert_eq!(codex_args.last().map(String::as_str), Some("prompt text"));
    }

    #[test]
    fn extract_slug_and_session_name_strip_markdown_and_extra_lines() {
        assert_eq!(
            extract_branch_slug("```\nfix-oauth-refresh\n```\nDone!", 30),
            "fix-oauth-refresh"
        );
        assert_eq!(
            extract_branch_slug("`add-naming-models`", 30),
            "add-naming-models"
        );
        assert_eq!(
            extract_session_name("\"Auth flow refactor.\"\nExtra explanation"),
            "Auth flow refactor"
        );
        assert_eq!(
            extract_session_name("**Per-group naming model**"),
            "Per-group naming model"
        );
    }
}
