//! Agent turns over persistent sessions: persist the user message, reuse
//! (or start / respawn) the chat session's process from
//! [`super::agent_runtime`], stream the turn's events to the UI, answer or
//! queue its `can_use_tool` requests, and persist the assistant messages,
//! tool activities, subagent runs, checkpoint and CLI session state with the
//! shared `claudette::chat` helpers.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use claudette::agent::{
    AgentEvent, AgentSettings, ControlRequestInner, StreamEvent, TokenUsage, WorkflowAgentProgress,
    WorkflowProgressEntry,
};
use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::code_trust::in_use::UntilExit;
use claudette::model::{ChatMessage, ChatRole, TurnToolActivity};

use super::review::posts;

use super::agent_runtime::{
    self as rt, Live, Pending, ReplyTo, Route, Signature, parse_always_allow, route_request,
};
use super::chat_ops::ComposerAttachment;
use super::{Event, ToastKind, Worker, with_db};

/// Composer options for one turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnOptions {
    pub model: Option<String>,
    /// The picker's backend (`None`: Anthropic / inferred from the model).
    pub backend_id: Option<String>,
    pub effort: Option<String>,
    pub plan_mode: bool,
    /// The composer's Thinking chip (`AgentSettings::thinking_enabled`).
    pub thinking: bool,
    pub fast: bool,
    /// `readonly` / `standard` / `full` (`permissions::tools_for_level`).
    /// The composer defaults to `full`.
    pub permission_level: String,
    /// Claude in Chrome. A session-level launch flag.
    pub chrome: bool,
    /// In interactive chats this follows the selected Claude model. IPC callers can specify it explicitly.
    pub disable_1m_context: bool,
}

impl Default for TurnOptions {
    fn default() -> Self {
        Self {
            model: Some("opus".to_string()),
            backend_id: None,
            effort: None,
            plan_mode: false,
            thinking: false,
            fast: false,
            permission_level: "full".to_string(),
            chrome: false,
            disable_1m_context: false,
        }
    }
}

impl TurnOptions {
    /// Match the interactive model picker without changing explicit IPC or
    /// unattended launch requests.
    pub fn for_composer(settings: &HashMap<String, String>, session: &str) -> Self {
        let mut options = Self::from_settings(settings, session);
        options.apply_context_limit(*crate::claude_models::DISABLE_1M);
        // An older session may have saved Fast when its alias pointed to
        // another model. Keep the stored preference for compatible models.
        if matches!(options.backend_id.as_deref(), None | Some("" | "anthropic"))
            && options
                .model
                .as_deref()
                .and_then(crate::claude_models::get)
                .is_some_and(|m| !m.fast)
        {
            options.fast = false;
        }
        options
    }

    pub fn apply_context_limit(&mut self, limited: bool) {
        use crate::claude_models::{effective, short_context};
        let provider = self.backend_id.as_deref();
        if let Some(model) = self.model.as_mut() {
            let active = effective(model, provider, limited);
            if active != model.as_str() {
                *model = active.to_owned();
            }
        }
        self.disable_1m_context = short_context(self.model.as_deref(), provider);
    }

    /// Seed a session's composer options from persisted per-session keys
    /// (`permission_level:{sid}`, `model:{sid}`, `model_provider:{sid}`,
    /// `effort_level:{sid}`, `plan_mode:{sid}`, `thinking_enabled:{sid}`,
    /// `fast_mode:{sid}`), falling back to global new-chat defaults
    /// (`default_*`) so settings and restricted sessions are preserved.
    pub fn from_settings(settings: &HashMap<String, String>, chat_session_id: &str) -> Self {
        let get = |k: &str| settings.get(k).map(String::as_str).map(str::trim);
        let non_empty = |k: &str| get(k).filter(|s| !s.is_empty()).map(str::to_string);
        let bool_of = |session_key: &str, default_key: &str| -> bool {
            match get(session_key) {
                Some("true") => true,
                Some("false") => false,
                _ => get(default_key) == Some("true"),
            }
        };
        let model = non_empty(&format!("model:{chat_session_id}"))
            .or_else(|| non_empty("default_model"))
            .or_else(|| Some("opus".to_string()));
        let backend_id = non_empty(&format!("model_provider:{chat_session_id}"))
            .or_else(|| non_empty("default_agent_backend"));
        let effort = non_empty(&format!("effort_level:{chat_session_id}"))
            .or_else(|| non_empty("default_effort"))
            .filter(|e| e != "auto");
        let permission_level = non_empty(&format!("permission_level:{chat_session_id}"))
            .or_else(|| non_empty("default_permission_level"))
            .filter(|lvl| claudette::permissions::is_known_level(lvl))
            .unwrap_or_else(|| "full".to_string());
        Self {
            model,
            backend_id,
            effort,
            plan_mode: bool_of(&format!("plan_mode:{chat_session_id}"), "default_plan_mode"),
            thinking: bool_of(
                &format!("thinking_enabled:{chat_session_id}"),
                "default_thinking",
            ),
            fast: bool_of(&format!("fast_mode:{chat_session_id}"), "default_fast_mode"),
            permission_level,
            chrome: bool_of(
                &format!("chrome_enabled:{chat_session_id}"),
                "default_chrome",
            ),
            disable_1m_context: false,
        }
    }
}

/// Incremental updates for the UI's live turn view.
#[derive(Debug, Clone)]
pub enum TurnUpdate {
    Started {
        pid: u32,
        harness: &'static str,
    },
    Context(usage::Context),
    TextDelta(String),
    ThinkingDelta(String),
    /// The agent is (or no longer is) compacting its context.
    Compacting(bool),
    /// The agent entered or left plan mode by itself.
    PlanMode(bool),
    /// A system row the turn wrote: a compaction divider or its summary.
    Note(ChatMessage),
    ToolStart {
        id: String,
        name: String,
    },
    ToolInputDelta {
        id: String,
        partial_json: String,
    },
    ToolResult {
        id: String,
        content: String,
        is_error: bool,
    },
    /// An `advisor` consultation's answer.
    Advisor {
        tool_use_id: String,
        text: Option<String>,
        error: Option<String>,
    },
    /// A main-chat assistant message was persisted (ends a text segment).
    AssistantPersisted(ChatMessage),
    Stderr(String),
    Finished {
        turn_id: Option<u64>,
        cost_usd: Option<f64>,
        duration_ms: Option<i64>,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        /// Context usage of the last request (including output).
        context_tokens: Option<usage::Context>,
        error: Option<String>,
    },
}

/// `(cost_usd, duration_ms, usage, error)` from the stream's terminal result.
type TurnOutcome = (Option<f64>, Option<i64>, Option<TokenUsage>, Option<String>);

fn now_secs() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default()
}

/// Flatten a tool_result `content` value to display text.
pub fn tool_result_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn context_tokens(u: &TokenUsage) -> u64 {
    let call = claudette::chat::assistant_usage_fields_from_result(u);
    call.input_tokens
        .saturating_add(call.cache_read_input_tokens.unwrap_or(0))
        .saturating_add(call.cache_creation_input_tokens.unwrap_or(0))
}

/// Keep the latest workflow entry per agent index, in index order.
pub fn latest_workflow_agents(entries: &[WorkflowProgressEntry]) -> Vec<WorkflowAgentProgress> {
    let mut by_index: std::collections::BTreeMap<i64, WorkflowAgentProgress> = Default::default();
    for e in entries {
        if let WorkflowProgressEntry::Agent(a) = e {
            by_index.insert(a.index, (**a).clone());
        }
    }
    by_index.into_values().collect()
}

struct TurnContext {
    workspace_id: String,
    repo_id: String,
    worktree: String,
    saved_session_id: Option<String>,
    turn_count: u32,
    name_edited: bool,
    has_invocation: bool,
    custom_instructions: Option<String>,
    ws_env: claudette::env::WorkspaceEnv,
    /// Everything read from settings for this turn.
    backend: claudette::agent_backend::AgentBackendConfig,
    gates: rt::BackendGates,
    additional_dirs: Vec<String>,
    always_allow: std::collections::HashSet<String>,
    /// Validated, factory-reviewer-capped permission level (`readonly`,
    /// `review`, `standard`, or `full`).
    effective_permission_level: String,
    /// The workspace was made to review a pull request from the project page.
    project_review: bool,
    /// The pull request such a session may ask the user to post on.
    review_post_url: Option<String>,
    /// The worktree's files stay as they are for what this turn starts.
    in_use: Arc<claudette::code_trust::in_use::InUse>,
}

/// The factory side of a send (`send_chat_message`'s factory read): make
/// the session a member when it has an unsettled run, release a lead's
/// held wakes on the owner's own message, and return the run's
/// `CLAUDETTE_*` variables for the agent's environment.
///
/// `by_owner` is decided on the async side ([`send_is_the_owners`]): this
/// runs on the blocking pool, where the orchestrator's task-local
/// "not the owner" scope does not reach.
fn factory_send(
    db: &claudette::db::Database,
    info: &claudette::factory::orchestration::SessionFactoryInfo,
    chat_session_id: &str,
    scheduled: bool,
    by_owner: bool,
) -> (Vec<(&'static str, String)>, Option<String>) {
    use super::factory::live::orchestrator as orch;
    orch::note_factory_session(info, chat_session_id);
    let released = match orch::release_on_owner_send(db, info, scheduled || !by_owner) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(target: "claudette::factory", error = %e, "could not release the lead's held wakes");
            None
        }
    };
    (orch::session_env_vars(info, chat_session_id), released)
}

/// Whether the send starting now is the owner's own: not inside the
/// orchestrator's `not_the_owner` scope, and not an agent shell's IPC call
/// (`from_agent`, carried explicitly through the UI hop).
fn send_is_the_owners(from_agent: bool) -> bool {
    super::factory::live::orchestrator::by_the_owner() && !from_agent
}

async fn prepare(
    w: &Worker,
    workspace_id: &str,
    chat_session_id: &str,
    options: &TurnOptions,
    scheduled: bool,
    from_agent: bool,
) -> Result<TurnContext, String> {
    let by_owner = send_is_the_owners(from_agent);
    let (ws_id, cs_id) = (workspace_id.to_string(), chat_session_id.to_string());
    let (bid, model) = (options.backend_id.clone(), options.model.clone());
    let requested_level = options.permission_level.clone();
    let runtime = w.runtime.clone();
    let (
        ws,
        repo,
        session,
        backend,
        gates,
        dirs,
        always,
        effective_permission_level,
        factory,
        (project_review, review_post_url),
    ) = with_db(w, move |db| {
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|ws| ws.id == ws_id)
            .ok_or("Workspace not found")?;
        let repo = db
            .get_repository(&ws.repository_id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        let session = db
            .get_chat_session(&cs_id)
            .map_err(|e| e.to_string())?
            .ok_or("Chat session not found")?;
        super::chat_ops::continuation::seed(db, &runtime, &session).map_err(|e| e.to_string())?;
        // Enforce factory reviewer permission cap (D31, fail closed):
        // a session that has had a review run is capped at `review` (or
        // `readonly` if requested), the same rule the send path applies.
        let factory_info = claudette::factory::orchestration::session_info(db, &cs_id)
            .map_err(|e| e.to_string())?;
        let validated_level = if claudette::permissions::is_known_level(&requested_level) {
            requested_level.as_str()
        } else {
            tracing::warn!(
                target: "claudette::egui",
                level = %requested_level,
                "unknown permission level — falling back to readonly"
            );
            "readonly"
        };
        let effective_level = factory_info
            .effective_level(Some(validated_level))
            .to_string();
        let factory = factory_send(db, &factory_info, &cs_id, scheduled, by_owner);
        let (backends, gates) = super::chat_ops::read_backends(db);
        let default = db.get_app_setting("default_agent_backend").ok().flatten();
        let backend = rt::select_backend(
            &backends,
            bid.as_deref(),
            model.as_deref(),
            default.as_deref(),
        )?;
        let dirs = claudette::session_dirs::list_session_dirs(db, &cs_id).unwrap_or_default();
        let always = parse_always_allow(
            db.get_app_setting(&format!("{}{}", rt::ALWAYS_ALLOW_PREFIX, repo.id))
                .ok()
                .flatten()
                .as_deref(),
        );
        Ok((
            ws,
            repo,
            session,
            backend,
            gates,
            dirs,
            always,
            effective_level,
            factory,
            (
                factory_info.project_review.is_some(),
                factory_info.post_url().map(str::to_string),
            ),
        ))
    })
    .await?;
    // A CLI, scheduled or remote send wakes the workspace, so it never shows
    // as asleep while an agent runs in it.
    if ws.sleeping {
        let workspace_id = ws.id.clone();
        super::lifecycle::dispatch(w, super::lifecycle::LifecycleCmd::Wake { workspace_id }).await;
    }
    let (session_vars, released) = factory;
    if let Some(factory_id) = released {
        super::factory::live::egui_host::emit_updated(w, &factory_id);
    }
    let worktree = ws
        .worktree_path
        .clone()
        .ok_or("Workspace has no worktree (archived?)")?;
    let default_branch = match repo.base_branch.clone() {
        Some(b) => b,
        None => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
            .await
            .unwrap_or_else(|_| "main".to_string()),
    };
    let in_use =
        claudette::code_trust::in_use::in_use(&w.db_path, std::path::Path::new(&worktree)).await?;
    // `.claudette.json` `instructions` take precedence over repository DB
    // settings. The repository's own copy counts, not the one on this branch.
    let custom_instructions = claudette::config::load_config(std::path::Path::new(&repo.path))
        .ok()
        .flatten()
        .and_then(|c| c.instructions)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| repo.custom_instructions.clone());
    Ok(TurnContext {
        workspace_id: ws.id.clone(),
        repo_id: repo.id.clone(),
        worktree,
        saved_session_id: session.session_id.clone().filter(|s| !s.trim().is_empty()),
        turn_count: session.turn_count,
        name_edited: session.name_edited,
        has_invocation: session.cli_invocation.is_some(),
        custom_instructions,
        ws_env: {
            let mut env =
                claudette::env::WorkspaceEnv::from_workspace(&ws, &repo.path, default_branch);
            env.session_vars = session_vars;
            env
        },
        backend,
        gates,
        additional_dirs: dirs,
        always_allow: always,
        effective_permission_level,
        project_review,
        review_post_url,
        in_use: Arc::new(in_use),
    })
}

pub(super) fn next_turn_id() -> u64 {
    static NEXT_TURN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT_TURN_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn finish_err(w: &Worker, cs: &str, turn_id: Option<u64>, e: String) {
    w.emitter.emit(Event::Turn {
        chat_session_id: cs.to_string(),
        update: TurnUpdate::Finished {
            turn_id,
            cost_usd: None,
            duration_ms: None,
            input_tokens: None,
            output_tokens: None,
            context_tokens: None,
            error: Some(e),
        },
    });
}

/// Build the turn's settings and runtime (backend env, Claude account,
/// extra CLI flags). The MCP config is filled in at spawn. Runs before the
/// message is saved, so a session without its review rules never starts.
async fn settings_for(
    w: &Worker,
    ctx: &TurnContext,
    chat_session_id: &str,
    options: &TurnOptions,
) -> Result<AgentSettings, String> {
    let backend = ctx.backend.clone();
    // Always check the secret store for custom/API backends regardless of
    // the persisted `has_secret` field (which `save_all` strips to `false`).
    let needs_secret = !matches!(
        backend.kind,
        claudette::agent_backend::AgentBackendKind::Anthropic
            | claudette::agent_backend::AgentBackendKind::CodexNative
            | claudette::agent_backend::AgentBackendKind::Antigravity
    );
    let secret = if needs_secret {
        let id = backend.id.clone();
        crate::backend::blocking(move || {
            claudette::plugin::load_secure_secret("agentBackendSecrets", &id)
        })
        .await
        .map_err(|e| e.to_string())??
    } else {
        None
    };
    let model = options.model.as_deref();
    let backend =
        super::settings::agents::send_probe::before_send(w, backend, model, &secret, ctx.gates)
            .await?;
    let mut runtime = rt::runtime_for(&backend, model, secret, ctx.gates)?;
    if ctx.project_review {
        claudette::ops::review_workspace::check_review_harness(runtime.harness)
            .map_err(|e| e.to_string())?;
    }
    let cs_id = chat_session_id.to_string();
    let session_rules = with_db(w, move |db| {
        claudette::pr_review::rules::session_rules(db, &cs_id).map_err(|e| e.to_string())
    })
    .await?;
    // The workspace's Claude account (`CLAUDE_CONFIG_DIR`). Fail closed so
    // an account resolution error never silently runs under another account.
    let ws_id = ctx.workspace_id.clone();
    let rt_in = runtime.clone();
    runtime = with_db(w, move |db| {
        let mut r = rt_in;
        claudette::claude_accounts::apply_workspace_account(db, &ws_id, &mut r)?;
        Ok(r)
    })
    .await?;
    let (claude_artifact_opt_in, team_agent_session_tabs_enabled) = with_db(w, |db| {
        Ok((
            claudette::documents::settings::claude_artifact_opt_in(db),
            team::enabled(db),
        ))
    })
    .await?;
    let extra_claude_flags = if runtime.harness == AgentBackendRuntimeHarness::ClaudeCode {
        let defs = w.runtime.flag_defs.load(false).await.unwrap_or_default();
        let repo = ctx.repo_id.clone();
        with_db(w, move |db| {
            claudette::claude_flags_store::resolve_for_repo(db, &defs, Some(&repo))
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(AgentSettings {
        model: options.model.clone(),
        effort: options.effort.clone(),
        plan_mode: options.plan_mode,
        thinking_enabled: options.thinking,
        fast_mode: options.fast,
        chrome_enabled: options.chrome && runtime.harness == AgentBackendRuntimeHarness::ClaudeCode,
        disable_1m_context: options.disable_1m_context,
        team_agent_session_tabs_enabled,
        backend_runtime: runtime,
        extra_claude_flags,
        claude_artifact_opt_in,
        additional_dirs: ctx.additional_dirs.clone(),
        review_session: ctx.effective_permission_level == "review",
        session_rules,
        ..AgentSettings::default()
    })
}

fn signature(settings: &AgentSettings, options: &TurnOptions, permission_level: &str) -> Signature {
    Signature {
        harness: settings.backend_runtime.harness,
        runtime_hash: settings.backend_runtime.hash.clone(),
        model: options.model.clone(),
        effort: settings.effort.clone(),
        permission_level: permission_level.to_string(),
        plan_mode: options.plan_mode,
        fast_mode: options.fast,
        thinking: options.thinking,
        chrome: settings.chrome_enabled,
        disable_1m_context: options.disable_1m_context,
        additional_dirs: settings.additional_dirs.clone(),
        extra_claude_flags: settings.extra_claude_flags.clone(),
    }
}

pub(super) mod attended;
mod branch_name;
pub(crate) mod env_drift;
pub(super) mod follow_up;
pub(super) mod migration;
pub(crate) mod notes;
mod outcome;
pub(crate) mod progress;
mod recording;
pub(crate) mod remote_control;
mod reuse;
mod team;
#[cfg(test)]
pub(super) mod test_live;
pub(super) mod wake;
use recording::TurnOwnerGuard;
pub(crate) mod usage;

type Session = (Arc<claudette::agent::AgentSession>, String, progress::Store);

async fn spawn_session(
    w: &Worker,
    ctx: &TurnContext,
    chat_session_id: &str,
    mut settings: AgentSettings,
    sig: Signature,
    allowed_tools: &[String],
    resolved_env: &claudette::env_provider::ResolvedEnv,
) -> Result<Session, String> {
    let harness = settings.backend_runtime.harness;
    let attribution = usage::recorder(ctx, &settings, chat_session_id);
    // Worker identity must not fall back to generation zero if the
    // optional MCP socket fails to start.
    let cs = chat_session_id.to_owned();
    let generation = with_db(w, move |db| {
        db.begin_subagent_generation(&cs).map_err(|e| e.to_string())
    })
    .await?;
    super::remote::forward::runs_invalidated(chat_session_id);
    let (bridge, mcp_config, hook) = match super::mcp_bridge::start(
        w,
        &ctx.workspace_id,
        &ctx.repo_id,
        chat_session_id,
        harness,
        generation,
    )
    .await
    {
        Ok((b, m, h)) => (Some(b), m, h),
        Err(e) => {
            tracing::warn!(target: "claudette::egui", error = %e, "MCP bridge failed to start");
            (None, None, None)
        }
    };
    settings.mcp_config = mcp_config;
    settings.hook_bridge = hook;
    let (cs, repo_rules) = (chat_session_id.to_string(), ctx.custom_instructions.clone());
    let composed = with_db(w, move |db| {
        let features = super::agent_prompt::McpFeatures::read(db, &cs, harness);
        Ok(super::agent_prompt::compose(
            harness,
            repo_rules.as_deref(),
            &features,
        ))
    })
    .await
    .unwrap_or_else(|_| ctx.custom_instructions.clone());
    let instructions = match harness {
        AgentBackendRuntimeHarness::Acp => {
            claudette::session_dirs::append_additional_dirs_instructions(
                composed.as_deref(),
                &settings.additional_dirs,
            )
        }
        _ => composed,
    };
    let (sid, is_resume) = match ctx.saved_session_id.clone() {
        Some(sid) if ctx.turn_count > 0 => (sid, true),
        _ => (uuid::Uuid::new_v4().to_string(), false),
    };
    let identity = crate::os::ipc_child_runs::registry().identity_for(chat_session_id);
    let spawn = |sid: String, is_resume: bool| {
        let settings = settings.clone();
        let identity = identity.clone();
        let instructions = instructions.clone();
        async move {
            rt::spawn(rt::Spawn {
                worktree: &ctx.worktree,
                session_id: &sid,
                is_resume,
                allowed_tools,
                custom_instructions: instructions.as_deref(),
                settings: &settings,
                permission_level: &ctx.effective_permission_level,
                review_post_url: ctx.review_post_url.as_deref(),
                ws_env: &ctx.ws_env,
                resolved_env,
                agent_identity: Some(&identity),
            })
            .await
            .map(|s| (s, sid))
        }
    };
    let (session, sid) = match spawn(sid.clone(), is_resume).await {
        Ok(ok) => ok,
        Err(e) if is_resume && !claudette::missing_cli::is_sentinel(&e) => {
            tracing::warn!(target: "claudette::egui", error = %e, "resume failed; starting fresh");
            spawn(uuid::Uuid::new_v4().to_string(), false).await?
        }
        Err(e) => return Err(e),
    };
    let session = Arc::new(session);
    super::usage::watch_codex(w, &session);
    let progress = progress::Store::default();
    let remote = remote_control::Bridge::new(settings.backend_runtime.claude_config_dir.clone());
    w.runtime.sessions.lock().await.insert(
        chat_session_id.to_string(),
        Live {
            session: session.clone(),
            workspace_id: ctx.workspace_id.clone(),
            sig,
            env: env_drift::Stamp::of(resolved_env),
            session_id: sid.clone(),
            allowed_tools: allowed_tools.to_vec(),
            exited_plan: false,
            mcp_config_dirty: false,
            _bridge: bridge,
            remote: remote.clone(),
            progress: progress.clone(),
            _shell_watch: super::background_tasks::watch(
                w,
                &session,
                &ctx.workspace_id,
                chat_session_id,
                remote,
                super::subagents::Observer::new(
                    w,
                    &session,
                    chat_session_id,
                    &ctx.repo_id,
                    generation,
                    progress.clone(),
                ),
                UntilExit::new(ctx.in_use.clone(), session.pid()),
            ),
            generation,
        },
    );
    follow_up::watch(w, ctx, chat_session_id, &session, generation, attribution);
    Ok((session, sid, progress))
}

/// Handle one `can_use_tool` request: answer now or show a card.
pub(super) async fn always_allowed(w: &Worker, repo: &str) -> std::collections::HashSet<String> {
    let key = format!("{}{}", rt::ALWAYS_ALLOW_PREFIX, repo);
    let value = with_db(w, move |db| {
        db.get_app_setting(&key).map_err(|e| e.to_string())
    })
    .await
    .ok()
    .flatten();
    parse_always_allow(value.as_deref())
}

pub(super) async fn route_control(
    w: &Worker,
    chat_session_id: &str,
    session: &claudette::agent::AgentSession,
    event: &StreamEvent,
    always_allow: &std::collections::HashSet<String>,
    child_generation: Option<i64>,
) {
    let StreamEvent::ControlRequest {
        request_id,
        request:
            ControlRequestInner::CanUseTool {
                tool_name,
                tool_use_id,
                input,
                ..
            },
    } = event
    else {
        return;
    };
    // What an answer given now echoes back; a card keeps the worker's id.
    let echoed = claudette::agent::strip_subagent_run_id(input);
    // Read before the lock: no SQLite while the sessions are held.
    let post_url = posts::post_url(w, chat_session_id, tool_name).await;
    let (route, workspace_id) = {
        let sessions = w.runtime.sessions.lock().await;
        let Some(live) = sessions
            .get(chat_session_id)
            .filter(|l| std::ptr::eq(session, l.session.as_ref()))
        else {
            return;
        };
        let mut route = route_request(
            tool_name,
            &echoed,
            &live.allowed_tools,
            &live.sig.permission_level,
            live.sig.plan_mode,
            live.exited_plan,
            always_allow,
        );
        if w.runtime.unattended.contains(chat_session_id) {
            route = attended::unwatched(route, tool_name, || {
                Route::Respond(claudette::chat::build_permission_response(
                    &live.allowed_tools,
                    live.sig.plan_mode,
                    live.exited_plan,
                    tool_name,
                    &echoed,
                ))
            });
        }
        // A reviewer's post is put to the user whoever started the turn, and
        // no earlier "Always allow" answers for it.
        if tool_name == "Bash" {
            match posts::judge(&live.allowed_tools, post_url.as_deref(), &echoed) {
                posts::Post::Ask => route = Route::Prompt(rt::PromptKind::Permission),
                posts::Post::Malformed => {
                    let url = post_url.as_deref().unwrap_or_default();
                    route = Route::Respond(posts::malformed_response(url));
                }
                posts::Post::No => {}
            }
        }
        (route, live.workspace_id.clone())
    };
    match route {
        Route::Respond(response) => {
            if let Err(e) = session.send_control_response(request_id, response).await {
                tracing::warn!(target: "claudette::egui", tool = %tool_name, error = %e, "control_response failed");
            }
        }
        Route::Prompt(kind) => {
            // A restart between routing and registration must not attach
            // an old worker prompt to a replacement connection.
            let sessions = w.runtime.sessions.lock().await;
            if sessions
                .get(chat_session_id)
                .is_none_or(|l| !std::ptr::eq(session, l.session.as_ref()))
            {
                return;
            }
            if child_generation.is_some() {
                session.child_request_put_to_user(request_id);
            }
            super::mcp_bridge::register(
                w,
                tool_use_id.clone(),
                Pending {
                    chat_session_id: chat_session_id.to_string(),
                    workspace_id,
                    tool_name: tool_name.clone(),
                    input: input.clone(),
                    kind,
                    reply_to: ReplyTo::Control {
                        request_id: request_id.clone(),
                        child_generation,
                    },
                },
            )
        }
    }
}

/// Resolve the workspace env-provider stack (`shell-env`, `dotenv`,
/// `nix-devshell`, `mise`, `direnv`, …) plus workspace input values.
async fn resolve_workspace_env(
    w: &Worker,
    ctx: &TurnContext,
) -> claudette::env_provider::ResolvedEnv {
    let code_trust = super::code_trust::of(w, &ctx.workspace_id).await;
    let info = claudette::plugin_runtime::host_api::WorkspaceInfo {
        id: ctx.workspace_id.clone(),
        name: ctx.ws_env.workspace_name.clone(),
        branch: ctx.ws_env.branch_name.clone(),
        worktree_path: ctx.worktree.clone(),
        repo_path: ctx.ws_env.root_path.clone(),
        repo_id: Some(ctx.repo_id.clone()),
        code_trust: Some(code_trust),
    };
    super::workspace_env::resolve(w, &info, ctx.project_review).await
}

pub(crate) fn new_activity(id: &str, name: &str, order: usize, ordinal: i32) -> TurnToolActivity {
    TurnToolActivity {
        id: uuid::Uuid::new_v4().to_string(),
        checkpoint_id: String::new(),
        tool_use_id: id.to_string(),
        tool_name: name.to_string(),
        input_json: String::new(),
        result_text: String::new(),
        summary: String::new(),
        sort_order: order as i32,
        assistant_message_ordinal: ordinal,
        agent_task_id: None,
        agent_description: None,
        agent_last_tool_name: None,
        agent_tool_use_count: None,
        agent_status: None,
        agent_tool_calls_json: "[]".to_string(),
        agent_thinking_blocks_json: "[]".to_string(),
        agent_result_text: None,
        workflow_progress_json: "[]".to_string(),
        agent_total_tokens: None,
        agent_duration_ms: None,
        agent_model: None,
        agent_model_source: None,
        agent_context_window: None,
    }
}

/// A UI-thread send (`Command::SendMessage`). `from_agent`: an agent
/// shell's IPC call (the D34 caller hint).
#[allow(clippy::too_many_arguments)]
pub async fn send_message(
    w: &Worker,
    workspace_id: String,
    chat_session_id: String,
    prompt: String,
    options: TurnOptions,
    attachments: Vec<ComposerAttachment>,
    from_agent: bool,
    cli: CliSend,
    queue_id: Option<u64>,
) {
    let (ws, cs) = (workspace_id, chat_session_id);
    let extras = SendExtras {
        ui_send: true,
        queue_id,
        from_agent,
        cli,
        ..SendExtras::default()
    };
    send_message_with(w, ws, cs, prompt, options, attachments, extras).await
}

/// `send_chat_message` inputs only the CLI / IPC path sets: the user row's id,
/// `@`-mentioned files expanded into the prompt, whether the send came from
/// outside the local composer (`unattended`), and the specific IPC acceptance
/// ack id (`send_ack_id`) for immediate dispatch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CliSend {
    pub message_id: Option<String>,
    pub mentioned_files: Vec<String>,
    pub unattended: bool,
    pub send_ack_id: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct DeferredSend {
    pub queue_id: Option<u64>,
    pub prompt: String,
    pub attachments: Vec<ComposerAttachment>,
    pub options: TurnOptions,
    pub from_agent: bool,
    pub cli: CliSend,
}

/// App-originated sends (the scheduler): the user row's `scheduled_task_id`
/// and a channel told once the turn is accepted (`Ok`, the process took
/// it) or refused before it started (`Err`).
#[derive(Debug, Default)]
pub struct SendExtras {
    pub ui_send: bool,
    pub queue_id: Option<u64>,
    pub scheduled_task_id: Option<String>,
    pub started: Option<tokio::sync::oneshot::Sender<Result<(), String>>>,
    /// The send came from an agent's shell (never the owner's).
    pub from_agent: bool,
    pub cli: CliSend,
}

pub async fn send_message_with(
    w: &Worker,
    workspace_id: String,
    chat_session_id: String,
    prompt: String,
    options: TurnOptions,
    attachments: Vec<ComposerAttachment>,
    extras: SendExtras,
) {
    let mut accepted = extras.started.or_else(|| {
        extras
            .cli
            .send_ack_id
            .and_then(|id| w.runtime.take_send_ack(&chat_session_id, id))
    });
    let turn_id = next_turn_id();
    let requeue = extras.ui_send && accepted.is_none();
    let mut finish_err = |w: &Worker, cs: &str, e: String| {
        if let Some(tx) = accepted.take() {
            let _ = tx.send(Err(e.clone()));
        }
        finish_err(w, cs, Some(turn_id), e)
    };

    // Atomically reserve turn ownership BEFORE prepare/spawn, and hold it
    // through persistence, checkpoint creation, and terminal event emission
    // so an older turn can never clobber a newer turn's live state.
    let reservation = if requeue {
        w.runtime.try_reserve_turn(
            &workspace_id,
            &chat_session_id,
            turn_id,
            rt::TurnKind::Hosted,
        )
    } else {
        w.runtime
            .reserve_turn(&workspace_id, &chat_session_id, turn_id)
            .map(|()| true)
    };
    match reservation {
        Ok(true) => {}
        Ok(false) => {
            let mut deferred_cli = extras.cli;
            deferred_cli.send_ack_id = None;
            w.emitter.emit(Event::SendDeferred {
                chat_session_id,
                send: Box::new(DeferredSend {
                    queue_id: extras.queue_id,
                    prompt,
                    attachments,
                    options,
                    from_agent: extras.from_agent,
                    cli: deferred_cli,
                }),
            });
            return;
        }
        Err(e) => return finish_err(w, &chat_session_id, e),
    }
    let _turn_owner_guard = TurnOwnerGuard {
        worker: w,
        chat_session_id: chat_session_id.clone(),
        turn_id,
    };

    let scheduled = extras.scheduled_task_id.is_some();
    let from_agent = extras.from_agent;
    let watched = extras.ui_send && !extras.cli.unattended && !from_agent;
    w.runtime.unattended.turn_started(&chat_session_id, watched);
    let mut ctx = match prepare(
        w,
        &workspace_id,
        &chat_session_id,
        &options,
        scheduled,
        from_agent,
    )
    .await
    {
        Ok(c) => c,
        Err(e) => return finish_err(w, &chat_session_id, e),
    };

    // Validate provider, workspace account and background-job ownership
    // before writing any user row. A refusal must leave a recoverable draft.
    claudette::env::wait_for_shell_env_probe().await;
    let settings = match settings_for(w, &ctx, &chat_session_id, &options).await {
        Ok(s) => s,
        Err(e) => return finish_err(w, &chat_session_id, e),
    };
    super::remote::forward::turn_settings(&ctx.workspace_id, &chat_session_id, &settings);
    let runtime_for_naming = settings.backend_runtime.clone();
    let harness = settings.backend_runtime.harness;
    let owner = migration::Owner::new(harness, settings.chrome_enabled);
    let mut attribution = usage::recorder(&ctx, &settings, &chat_session_id);
    let is_native_compact =
        prompt.trim() == "/compact" && harness == AgentBackendRuntimeHarness::CodexAppServer;
    // Codex compaction has no attachment slot. Refuse before saving
    // the message so the composer can restore the complete draft.
    if is_native_compact && !attachments.is_empty() {
        return finish_err(
            w,
            &chat_session_id,
            "/compact does not accept attachments — clear the attachments before invoking it."
                .into(),
        );
    }
    let allowed_tools = claudette::permissions::tools_for_level(&ctx.effective_permission_level);
    let sig = signature(&settings, &options, &ctx.effective_permission_level);
    // A running process is checked against the environment as it is now.
    // Unchanged providers answer from the cache, without terminal output.
    let live = w
        .runtime
        .sessions
        .lock()
        .await
        .contains_key(&chat_session_id);
    let current_env = if live {
        Some(resolve_workspace_env(w, &ctx).await)
    } else {
        None
    };
    let stamp = current_env.as_ref().map(env_drift::Stamp::of);
    let prepared = reuse::prepare(w, &chat_session_id, &sig, &allowed_tools, stamp.as_ref());
    let reusable = match prepared.await {
        Ok(s) => s,
        Err(e) => return finish_err(w, &chat_session_id, e),
    };

    let migration = if reusable.is_none() {
        match migration::prepare(w, &mut ctx, &chat_session_id, owner, is_native_compact).await {
            Ok(prelude) => prelude,
            Err(e) => return finish_err(w, &chat_session_id, e),
        }
    } else {
        None
    };

    // Persist the user message (and its attachments) first.
    let user_msg = recording::prompt(
        &ctx.workspace_id,
        &chat_session_id,
        prompt.clone(),
        extras.cli.message_id.clone(),
        extras.scheduled_task_id,
    );
    let files = match super::chat_ops::save_prompt(w, &user_msg, &attachments).await {
        Ok(files) => files,
        Err(e) => return finish_err(w, &chat_session_id, format!("Failed to save message: {e}")),
    };
    w.emitter.emit(Event::UserMessagePersisted {
        msg: user_msg.clone(),
        attachments: files,
        steering: false,
    });

    // Only a new process consumes the workspace environment; a chat with
    // no process resolves it here, after the prompt is on screen.
    let started = Instant::now();
    let new_session = reusable.is_none();
    let start = async || {
        let resolved;
        let env = match &current_env {
            Some(env) => env,
            None => {
                resolved = resolve_workspace_env(w, &ctx).await;
                &resolved
            }
        };
        notes::env_trust(w, &ctx.workspace_id, &chat_session_id, env).await;
        let (settings, sig) = (settings.clone(), sig.clone());
        spawn_session(
            w,
            &ctx,
            &chat_session_id,
            settings,
            sig,
            &allowed_tools,
            env,
        )
        .await
    };
    let (mut session, mut sid, mut progress) = match reusable {
        Some(existing) => existing,
        None => match start().await {
            Ok(s) => s,
            Err(e) => return finish_err(w, &chat_session_id, e),
        },
    };
    let _turn_anchor_guard = recording::anchor(w, &user_msg);
    let publish_commands = |commands| {
        w.emitter.emit(Event::SlashResult(
            super::chat_ops::slash::Outcome::Advertised {
                workspace: workspace_id.clone(),
                session: chat_session_id.clone(),
                provider: options.backend_id.clone(),
                source: if harness == AgentBackendRuntimeHarness::AntigravityAcp {
                    "antigravity"
                } else {
                    "acp"
                },
                commands,
            },
        ));
    };
    if new_session {
        // Include commands sent during ACP initialization. On a change
        // of harness, an empty list clears the previous process's menu.
        publish_commands(session.acp_available_commands().await);
    }
    // ACP harnesses change model / effort / mode live.
    let configure = async |session: &claudette::agent::AgentSession| {
        if !matches!(
            harness,
            AgentBackendRuntimeHarness::AntigravityAcp | AgentBackendRuntimeHarness::Acp
        ) {
            return;
        }
        let level = match ctx.effective_permission_level.as_str() {
            "full" => claudette::agent::AcpPermissionLevel::Full,
            "standard" => claudette::agent::AcpPermissionLevel::Standard,
            _ => claudette::agent::AcpPermissionLevel::Readonly,
        };
        let _ = session
            .update_acp_session_config(
                options.model.as_deref(),
                options.effort.as_deref(),
                level,
                options.plan_mode,
            )
            .await;
    };
    configure(&session).await;

    let file_attachments: Vec<claudette::agent::FileAttachment> = attachments
        .iter()
        .map(ComposerAttachment::to_file_attachment)
        .collect();
    // Keep a migration local until the new process has launched. A failed
    // spawn must not seed an unrelated retry on the original process.
    let transferring = migration.is_some();
    let prelude = migration.or_else(|| {
        (!is_native_compact)
            .then(|| w.runtime.take_history_prelude(&chat_session_id))
            .flatten()
    });
    let history = ctx.turn_count > 0 || prelude.is_some();
    // `@`-mentions expand into the agent's copy only.
    let expanded = if extras.cli.mentioned_files.is_empty() {
        prompt.clone()
    } else {
        claudette::file_expand::expand_file_mentions(
            std::path::Path::new(&ctx.worktree),
            &prompt,
            &extras.cli.mentioned_files,
        )
        .await
    };
    let sent = prelude.as_deref().map_or_else(
        || expanded.clone(),
        |p| claudette::agent::history_seeder::merge_prelude_with_user_message(p, &expanded),
    );
    let deliver = async |session: &claudette::agent::AgentSession| {
        if is_native_compact {
            return session.start_compact().await;
        }
        let id = uuid::Uuid::new_v4().to_string();
        session
            .send_turn_with_uuid(&sent, &file_attachments, &id)
            .await
    };
    let mut turn = deliver(&session).await;
    if let Err(error) = &turn
        && !new_session
    {
        // The process went away between turns. Resume the conversation in a
        // new one; the prompt is already saved, so a retry would repeat it.
        tracing::warn!(target: "claudette::egui", %error, "agent process is gone; respawning");
        let ids = w.runtime.close(&chat_session_id).await;
        super::mcp_bridge::resolved(w, &chat_session_id, ids);
        match start().await {
            Ok(s) => (session, sid, progress) = s,
            Err(e) => return finish_err(w, &chat_session_id, e),
        }
        configure(&session).await;
        turn = deliver(&session).await;
    }
    let mut handle = match turn {
        Ok(h) => h,
        Err(e) => {
            // A failed transfer still has its old persisted id. A retry
            // rebuilds that history if needed. Never carry it back into
            // the original runtime. Keep fork/rollback preludes for retry.
            if !transferring {
                w.runtime.set_history_prelude(&chat_session_id, prelude);
            }
            // The process died between turns: forget it so the next send respawns.
            let ids = w.runtime.close(&chat_session_id).await;
            super::mcp_bridge::resolved(w, &chat_session_id, ids);
            return finish_err(w, &chat_session_id, e);
        }
    };

    if let Ok(mut running) = w.running.lock() {
        running.insert(chat_session_id.clone(), handle.pid);
    }
    super::subagents::watch_processes(w, &chat_session_id, &session);
    // Every turn, the scheduler's and the factory's included, becomes a
    // live turn in the UI (Stop, guards, tray count, rollback checks).
    w.emitter.emit(Event::TurnStarted {
        workspace_id: ctx.workspace_id.clone(),
        chat_session_id: chat_session_id.clone(),
        pid: handle.pid,
        turn_id,
    });
    if let Some(tx) = accepted.take() {
        let _ = tx.send(Ok(()));
    }
    let emit = |update: TurnUpdate| {
        w.emitter.emit(Event::Turn {
            chat_session_id: chat_session_id.clone(),
            update,
        })
    };
    emit(TurnUpdate::Started {
        pid: handle.pid,
        harness: rt::harness_label(harness),
    });

    // Claude accepts our UUID, whereas Codex and ACP issue their own
    // ids at init. Never count a temporary UUID as an extra session.
    let mut registered = if !new_session {
        Some(sid.clone())
    } else if harness == AgentBackendRuntimeHarness::ClaudeCode || ctx.turn_count > 0 {
        migration::register(w, &ctx, &chat_session_id, &sid, owner).await
    } else {
        None
    };

    if !new_session {
        outcome::begin(w, &sid, ctx.turn_count + 1).await;
    }

    // The first prompt names the session, and once per workspace also the
    // workspace and its branch.
    let name_session = !history && !ctx.name_edited && !prompt.trim_start().starts_with('/');
    let rename = branch_name::claim(w, &ctx.workspace_id).await;
    if name_session || rename.is_some() {
        let w2 = w.clone();
        let (cs, wt, p, env, model) = (
            chat_session_id.clone(),
            ctx.worktree.clone(),
            prompt.clone(),
            ctx.ws_env.clone(),
            options.model.clone(),
        );
        let in_use = ctx.in_use.clone();
        crate::backend::spawn_detached(async move {
            // The naming agent starts in the worktree too.
            let _in_use = in_use;
            let target = super::chat_ops::naming_target(&w2, runtime_for_naming, model).await;
            let session = async {
                if name_session {
                    super::chat_ops::auto_name_session(
                        &w2,
                        cs,
                        wt.clone(),
                        p.clone(),
                        target.clone(),
                        env.clone(),
                    )
                    .await;
                }
            };
            let branch = async {
                if let Some(claim) = rename {
                    branch_name::run(&w2, claim, &wt, &p, &env, &target).await;
                }
            };
            tokio::join!(session, branch);
        });
    }

    let mut recording = recording::Recording::new(&ctx.repo_id);
    let mut result: Option<TurnOutcome> = None;
    let mut stderr_tail: Vec<String> = Vec::new();
    let mut process_died = false;
    let mut end = outcome::End::Result(None);
    let mut failed = false;
    let mut ready = !new_session;
    let mut factory_turn =
        super::factory::live::orchestrator::TurnObserver::for_session(&chat_session_id);

    let mut pending_result_stream: Option<AgentEvent> = None;

    let mut has_invocation = ctx.has_invocation;
    while let Some(event) = handle.event_rx.recv().await {
        factory_turn.observe(&event);
        // Hold back the terminal `Result` event from remote clients until
        // after `checkpoint-created` is published (clients expect
        // `checkpoint-created` before `Result`).
        if matches!(event, AgentEvent::Stream(StreamEvent::Result { .. })) {
            pending_result_stream = Some(event.clone());
        } else {
            super::remote::bus::agent_stream(&ctx.workspace_id, &chat_session_id, &event);
        }
        let Some(event) = recording
            .observe(
                w,
                &ctx.workspace_id,
                &chat_session_id,
                &mut attribution,
                event,
            )
            .await
        else {
            continue;
        };
        match event {
            AgentEvent::Stream(ref ev @ StreamEvent::ControlRequest { .. }) => {
                route_control(w, &chat_session_id, &session, ev, &ctx.always_allow, None).await;
            }
            AgentEvent::Stream(StreamEvent::System {
                ref subtype,
                ref session_id,
                ref command_line,
                ..
            }) => {
                if subtype == "command_line"
                    && !has_invocation
                    && let Some(line) = command_line
                    && !line.trim().is_empty()
                {
                    has_invocation =
                        super::sessions::capture_invocation(w, &chat_session_id, line).await;
                }
                ready |= subtype == "init";
                if subtype == "acp_commands_updated" {
                    publish_commands(session.acp_available_commands().await);
                }
                if subtype == "init"
                    && let Some(canonical) = session_id.as_deref().map(str::trim)
                    && !canonical.is_empty()
                    && canonical != sid
                {
                    sid = canonical.to_string();
                    if let Some(l) = w.runtime.sessions.lock().await.get_mut(&chat_session_id) {
                        l.session_id = sid.clone();
                    }
                }
                if subtype == "init" && registered.as_deref() != Some(sid.as_str()) {
                    registered = migration::register(w, &ctx, &chat_session_id, &sid, owner).await;
                }
            }
            AgentEvent::Stream(StreamEvent::Result {
                subtype,
                result: text,
                total_cost_usd,
                duration_ms,
                usage,
                is_error,
                ..
            }) => {
                end = outcome::End::Result(claudette::model::EndReason::for_turn_result(
                    &subtype,
                    is_error,
                    text.as_deref(),
                ));
                let err = if is_error.unwrap_or(false) || subtype.starts_with("error") {
                    Some(text.unwrap_or_else(|| subtype.clone()))
                } else {
                    None
                };
                failed = err.is_some();
                result = Some((total_cost_usd, duration_ms, usage, err));
                break;
            }
            AgentEvent::Stderr(line) => {
                stderr_tail.push(line.clone());
                if stderr_tail.len() > 20 {
                    stderr_tail.remove(0);
                }
                emit(TurnUpdate::Stderr(line));
            }
            AgentEvent::ProcessExited(code) => {
                process_died = true;
                end = outcome::End::Exited { code, ready };
                if result.is_none() {
                    let tail = stderr_tail.join("\n");
                    let msg = match code {
                        Some(0) => "Agent exited without a result".to_string(),
                        Some(c) => format!("Agent exited with code {c}"),
                        None => "Agent was stopped".to_string(),
                    };
                    let msg = if tail.is_empty() {
                        msg
                    } else {
                        format!("{msg}\n{tail}")
                    };
                    result = Some((
                        None,
                        Some(started.elapsed().as_millis() as i64),
                        None,
                        Some(msg),
                    ));
                }
                break;
            }
            _ => {}
        }
    }

    // Keep `w.running` and `TurnOwnerGuard` held until persistence, checkpoint
    // creation, and terminal event emission finish; drop `TurnAnchorGuard`
    // once the stream has ended (condition on matching `user_msg.id`).
    drop(_turn_anchor_guard);
    // A dead process can't answer its prompts; forget both.
    let gone = process_died || result.is_none();
    factory_turn.finish_review(w, gone);
    if gone {
        let ids = w.runtime.close(&chat_session_id).await;
        super::mcp_bridge::resolved(w, &chat_session_id, ids);
    } else {
        // Prompts the turn left behind are stale once it ends.
        let ids = w.runtime.drain_turn_prompts(&chat_session_id);
        super::mcp_bridge::resolved(w, &chat_session_id, ids);
    }

    let (cost, duration, usage, error) =
        result.unwrap_or((None, None, None, Some("Agent stream ended".into())));
    let recording::Recorded {
        signed_out,
        compacted,
        tools,
        assistant_ordinal,
        last_assistant_id,
        pending_usage,
        last_context,
    } = recording.finish();

    // Cost on the last assistant message, session state, checkpoint + tools.
    let anchor = last_assistant_id
        .clone()
        .unwrap_or_else(|| user_msg.id.clone());
    {
        let (cs_id, saved_sid, turns, last) = (
            chat_session_id.clone(),
            sid.clone(),
            ctx.turn_count + 1,
            last_assistant_id.clone(),
        );
        let ok = error.is_none();
        let reported = usage.clone();
        let canonical = (registered.as_deref() != Some(saved_sid.as_str()))
            .then(|| (ctx.workspace_id.clone(), ctx.repo_id.clone()));
        let saved = with_db(w, move |db| {
            if let (Some(id), Some(u)) = (last.as_deref(), reported.as_ref())
                && let Err(error) = usage::fill_missing(db, id, u)
            {
                tracing::warn!(target: "claudette::egui", %error, "failed to save message usage");
            }
            if let (Some(id), Some(c)) = (last.as_deref(), cost) {
                let _ = db.update_chat_message_cost(id, c, duration.unwrap_or(0));
            }
            if ok {
                if let Some((ws, repo)) = canonical {
                    migration::bind(db, &cs_id, &saved_sid, turns, owner, &ws, &repo)
                        .map_err(|e| e.to_string())?;
                } else {
                    db.save_chat_session_state(&cs_id, &saved_sid, turns)
                        .map_err(|e| e.to_string())?;
                    let _ = db.update_agent_session_turn(&saved_sid, turns);
                }
            }
            Ok(())
        })
        .await;
        if ok && saved.is_ok() {
            w.emitter.emit(Event::SessionAdvanced {
                chat_session_id: chat_session_id.clone(),
                session_id: sid.clone(),
                turns,
            });
        }
    }
    // A reply may quote a sign-in error. Only a failed turn is one.
    if failed && signed_out {
        end = outcome::End::SignedOut;
    }
    outcome::settle(w, &ctx, &chat_session_id, &sid, history, end, &stderr_tail).await;
    let checkpoint = recording::checkpoint(
        w,
        &ctx.workspace_id,
        &chat_session_id,
        &anchor,
        &ctx.worktree,
    )
    .await;
    if let Some(ev) = pending_result_stream {
        super::remote::bus::agent_stream(&ctx.workspace_id, &chat_session_id, &ev);
    }
    if let Some(cp) = checkpoint
        && !tools.is_empty()
        && let Err(e) = progress
            .save(
                w,
                &chat_session_id,
                cp.id,
                assistant_ordinal.max(1),
                tools,
                ctx.worktree.clone(),
                options.model.clone(),
            )
            .await
    {
        tracing::warn!(target:"claudette::egui",error=%e,"could not save checkpoint activities");
    }

    // Finish before the dashboard refresh and factory budget decisions.
    // A usage error must never turn a delivered prompt into a failed turn.
    if let Some(write) = pending_usage
        && let Err(error) = with_db(w, move |db| write.write(db).map_err(|e| e.to_string())).await
    {
        tracing::warn!(target: "claudette::egui", %error, "failed to record turn usage");
    }
    emit(recording::finished(
        turn_id,
        (cost, duration, usage, error),
        last_context,
        compacted,
    ));
    // Release turn ownership before settling factory/review hooks so any
    // follow-up turn triggered by `factory_turn.finish` can reserve cleanly.
    drop(_turn_owner_guard);
    // Settle the factory run, run the review loop and wake the lead.
    factory_turn.finish(w, &chat_session_id);
}

/// Stop the running turn. Codex and ACP interrupt in place; Claude Code's
/// interrupt ends the process, so its session is forgotten and resumed on
/// the next send.
/// `from_agent`: an agent shell's IPC `stop_agent` (never the owner's stop).
pub async fn stop(w: &Worker, chat_session_id: String, from_agent: bool) {
    if !stop_if_running(w, chat_session_id, from_agent).await {
        w.emitter
            .toast(ToastKind::Info, "No running agent in this session");
    }
}

/// Factory cleanup can legitimately find a lead that has already
/// exited. Report whether there was a session to interrupt, preserving
/// the same send barrier and settlement as an explicit stop.
pub(super) async fn stop_if_running(w: &Worker, chat_session_id: String, from_agent: bool) -> bool {
    // A factory send that is starting this session's agent finishes first,
    // and the run settles `stopped` before the turn end the stop causes.
    super::factory::live::orchestrator::wait_for_send(w, &chat_session_id).await;
    // A stopped review reviewed nothing; before the interrupt ends its turn.
    super::review::turn::on_user_stop(&chat_session_id);
    {
        use super::factory::live::orchestrator as orch;
        if from_agent {
            orch::not_the_owner(orch::on_user_stop(w, &chat_session_id)).await;
        } else {
            orch::on_user_stop(w, &chat_session_id).await;
        }
    }
    let session = {
        let sessions = w.runtime.sessions.lock().await;
        sessions.get(&chat_session_id).map(|l| {
            (
                l.session.clone(),
                l.sig.harness,
                l.session_id.clone(),
                l.workspace_id.clone(),
            )
        })
    };
    let Some((session, harness, sid, workspace)) = session else {
        return false;
    };
    outcome::stopped(w, &sid).await;
    match session.interrupt_turn().await {
        Ok(()) => notes::post(w, &workspace, &chat_session_id, "Agent stopped".into()).await,
        // `halt_turn_then_end`: an interrupt the harness refuses ends the
        // process instead, so Stop always stops.
        Err(e) => {
            tracing::warn!(target: "claudette::egui", error = %e, "interrupt failed; ending the agent");
            let ids = w.runtime.close(&chat_session_id).await;
            super::mcp_bridge::resolved(w, &chat_session_id, ids);
            notes::post(w, &workspace, &chat_session_id, "Agent stopped".into()).await;
        }
    }
    if harness == AgentBackendRuntimeHarness::ClaudeCode {
        let ids = w.runtime.close(&chat_session_id).await;
        super::mcp_bridge::resolved(w, &chat_session_id, ids);
    } else {
        let ids = w.runtime.drain_turn_prompts(&chat_session_id);
        super::mcp_bridge::resolved(w, &chat_session_id, ids);
    }
    true
}

/// Tear down a session's process (session archived / workspace archived).
pub async fn close_session(w: &Worker, chat_session_id: String) {
    let ids = w.runtime.close(&chat_session_id).await;
    super::mcp_bridge::resolved(w, &chat_session_id, ids);
}

/// Reset the agent's resume state without archiving the chat or losing history.
/// Shared by the command palette and CLI.
pub async fn reset_session(w: &Worker, id: String) -> Result<(), String> {
    use claudette::model::EndReason;
    let cs = id.clone();
    let persisted = super::with_db(w, move |db| {
        Ok(db
            .get_chat_session(&cs)
            .map_err(|e| e.to_string())?
            .and_then(|s| s.session_id))
    })
    .await?;
    // Stops the process and denies its pending prompts.
    close_session(w, id.clone()).await;
    let chat_id = id.clone();
    super::with_db(w, move |db| {
        db.clear_chat_session_state(&chat_id)
            .map_err(|e| e.to_string())?;
        if let Some(sid) = persisted.as_deref().filter(|s| !s.is_empty()) {
            let _ = db.end_agent_session(sid, EndReason::Stopped);
        }
        Ok(())
    })
    .await?;
    w.runtime.set_history_prelude(&id, None);
    w.emitter.emit(super::Event::SessionReset(id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    use claudette::db::Database;

    /// A worker over a database with repository `r` and workspace `w`.
    pub(super) fn worker() -> (tempfile::TempDir, Worker, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("db");
        let db = Database::open(&db_path).unwrap();
        let mut repo = repository("r");
        repo.path = dir.path().join("repo").to_string_lossy().into_owned();
        repo.base_branch = Some("main".into());
        std::fs::create_dir(&repo.path).unwrap();
        db.insert_repository(&repo).unwrap();
        let mut ws = workspace("w");
        let tree = dir.path().join("tree");
        std::fs::create_dir(&tree).unwrap();
        ws.worktree_path = Some(tree.to_string_lossy().into_owned());
        db.insert_workspace(&ws).unwrap();
        let (emitter, _) = super::super::Emitter::test_pair();
        let w = Worker {
            emitter,
            db_path,
            running: Default::default(),
            runtime: Default::default(),
        };
        (dir, w, db)
    }

    #[tokio::test]
    async fn a_send_wakes_the_workspace_and_reads_the_repositorys_instructions() {
        let (dir, w, db) = worker();
        let cs = db.create_chat_session("w").unwrap().id;
        db.set_workspace_sleeping("w", true).unwrap();
        for (place, text) in [("repo", "from the repository"), ("tree", "from the branch")] {
            let json = serde_json::json!({ "instructions": text }).to_string();
            std::fs::write(dir.path().join(place).join(".claudette.json"), json).unwrap();
        }
        let ctx = prepare(&w, "w", &cs, &TurnOptions::default(), false, false)
            .await
            .unwrap();
        assert_eq!(
            ctx.custom_instructions.as_deref(),
            Some("from the repository")
        );
        assert!(!db.list_workspaces().unwrap()[0].sleeping);
    }

    #[tokio::test]
    async fn the_artifacts_opt_out_reaches_the_agent() {
        use claudette::documents::settings::set_claude_artifacts_mode;
        use claudette::model::ClaudeArtifactsMode;
        let (_dir, w, db) = worker();
        let cs = db.create_chat_session("w").unwrap().id;
        let options = TurnOptions::default();
        let ctx = prepare(&w, "w", &cs, &options, false, false).await.unwrap();
        let on = settings_for(&w, &ctx, &cs, &options).await.unwrap();
        assert!(on.claude_artifact_opt_in);
        set_claude_artifacts_mode(&db, ClaudeArtifactsMode::ArtifactsOff).unwrap();
        let off = settings_for(&w, &ctx, &cs, &options).await.unwrap();
        assert!(!off.claude_artifact_opt_in);
    }

    /// The owner check runs before the DB hop: on the blocking pool the
    /// orchestrator's task-local scope is gone, and every factory send
    /// would release the lead's held wakes as if the owner had sent it.
    #[tokio::test]
    async fn only_the_owners_send_is_the_owners() {
        use crate::backend::factory::live::orchestrator::not_the_owner;
        assert!(send_is_the_owners(false));
        assert!(!not_the_owner(async { send_is_the_owners(false) }).await);
        let on_the_pool = not_the_owner(async {
            tokio::task::spawn_blocking(super::super::factory::live::orchestrator::by_the_owner)
                .await
                .unwrap()
        })
        .await;
        assert!(on_the_pool, "the scope does not reach the blocking pool");
        assert!(!send_is_the_owners(true), "an agent shell's IPC send");
        // Explicit provenance: no note to expire or leak into a later send.
        assert!(send_is_the_owners(false));
    }

    #[test]
    fn flattens_tool_results() {
        assert_eq!(tool_result_text(&serde_json::json!("ok")), "ok");
        assert_eq!(
            tool_result_text(
                &serde_json::json!([{"type":"text","text":"a"},{"type":"text","text":"b"}])
            ),
            "a\nb"
        );
        assert_eq!(tool_result_text(&serde_json::Value::Null), "");
    }

    #[test]
    fn default_options_match_the_composer() {
        let o = TurnOptions::default();
        assert_eq!(o.permission_level, "full");
        assert!(!o.plan_mode);
        assert!(o.backend_id.is_none());
    }

    #[test]
    fn context_uses_final_request_instead_of_turn_aggregate() {
        let u: TokenUsage = serde_json::from_value(serde_json::json!({
            "input_tokens": 94000, "output_tokens": 851,
            "iterations": [{"input_tokens": 23500, "output_tokens": 211,
                "cache_read_input_tokens": 230, "cache_creation_input_tokens": 20}]
        }))
        .unwrap();
        assert_eq!(context_tokens(&u), 23750);
    }

    #[test]
    fn context_tokens_sum_input_and_cache() {
        let u: TokenUsage = serde_json::from_value(serde_json::json!({
            "input_tokens": 10, "output_tokens": 5,
            "cache_read_input_tokens": 100, "cache_creation_input_tokens": 1
        }))
        .unwrap();
        assert_eq!(context_tokens(&u), 111);
    }

    #[test]
    fn workflow_keeps_the_latest_entry_per_agent() {
        let entries: Vec<WorkflowProgressEntry> = serde_json::from_value(serde_json::json!([
            {"type": "workflow_phase", "index": 0, "title": "Review"},
            {"type": "workflow_agent", "index": 1, "label": "a", "state": "queued"},
            {"type": "workflow_agent", "index": 0, "label": "b", "state": "progress"},
            {"type": "workflow_agent", "index": 1, "label": "a", "state": "done"}
        ]))
        .unwrap();
        let agents = latest_workflow_agents(&entries);
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0].label, "b");
        assert_eq!(agents[1].state, "done");
    }

    #[test]
    fn signature_tracks_spawn_time_options() {
        let s = AgentSettings::default();
        let a = signature(&s, &TurnOptions::default(), "full");
        let s_effort = AgentSettings {
            effort: Some("high".into()),
            ..AgentSettings::default()
        };
        let b = signature(&s_effort, &TurnOptions::default(), "full");
        assert!(rt::drifted(&a, false, &b));
        let s_flags = AgentSettings {
            extra_claude_flags: vec![("--verbose".into(), None)],
            ..AgentSettings::default()
        };
        let f = signature(&s_flags, &TurnOptions::default(), "full");
        assert!(rt::drifted(&a, false, &f));
        let c = signature(&s, &TurnOptions::default(), "standard");
        assert!(rt::drifted(&a, false, &c));
    }

    #[test]
    fn updated_claude_aliases_ignore_inherited_fast_mode_only_in_the_interactive_composer() {
        for (id, fast) in [
            ("opus", false),
            ("sonnet", false),
            ("claude-opus-5-6", false),
            ("claude-opus-5-5", true),
        ] {
            let settings = HashMap::from([
                ("model:c".to_owned(), id.to_owned()),
                ("fast_mode:c".to_owned(), "true".to_owned()),
            ]);
            assert!(TurnOptions::from_settings(&settings, "c").fast);
            let composer = TurnOptions::for_composer(&settings, "c");
            assert_eq!(composer.model.as_deref(), Some(id));
            assert_eq!(composer.fast, fast);
        }
    }

    #[test]
    fn turn_options_restores_session_restrictions_and_global_defaults() {
        let mut settings = HashMap::new();
        settings.insert("default_model".into(), "sonnet".into());
        settings.insert("default_effort".into(), "high".into());
        settings.insert("default_plan_mode".into(), "true".into());
        settings.insert("default_thinking".into(), "true".into());
        settings.insert("default_fast_mode".into(), "true".into());
        settings.insert("permission_level:s1".into(), "readonly".into());
        settings.insert("model:s1".into(), "haiku".into());
        settings.insert("chrome_enabled:s1".into(), "true".into());

        let s1 = TurnOptions::from_settings(&settings, "s1");
        assert_eq!(s1.permission_level, "readonly");
        assert_eq!(s1.model.as_deref(), Some("haiku"));
        assert_eq!(s1.effort.as_deref(), Some("high"));
        assert!(s1.plan_mode);
        assert!(s1.thinking);
        assert!(s1.fast);
        assert!(s1.chrome);

        let s2 = TurnOptions::from_settings(&settings, "s2");
        assert_eq!(s2.permission_level, "full");
        assert_eq!(s2.model.as_deref(), Some("sonnet"));
        assert!(!s2.chrome);
        assert_eq!(s2.effort.as_deref(), Some("high"));
    }
}
