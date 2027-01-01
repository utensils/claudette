//! Dedicated MCP bridge [`Sink`] for Claudette Chat.
//!
//! Handles `AppChatToolList`, `AskUser`, and all 15 `claudette_*` tools in
//! `claudette::app_chat::tools`. Every other bridge payload (workspace
//! attachments, documents, factory lead tools, etc.) fails closed.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tokio::sync::{RwLock, oneshot};

use claudette::agent_backend::AgentBackendConfig;
use claudette::agent_mcp::bridge::Sink;
use claudette::agent_mcp::protocol::{BridgePayload, BridgeResponse};
use claudette::app_chat::{
    AppChatFactoryProposal, settings_registry,
    tools::{
        self, CreateRoutineArgs, CreateWorkspaceArgs, ListFactoriesArgs, ListRoutinesArgs,
        ListSettingsArgs, ListWorkspacesArgs, ManageRoutineArgs, ProposeFactoryArgs, RoutineAction,
        SaveRecipeTemplateArgs, SendPromptArgs, UpdateSettingArgs, ValidateWorkflowArgs,
    },
};
use claudette::db::Database;
use claudette::factory::lua_settings;
use claudette::factory::lua_workflow::{
    self, WorkflowSimulationInput, simulate_lua_workflow, validate_lua_workflow,
};
use claudette::factory::proposal;
use claudette::factory::recipe;
use claudette::factory::templates;
use claudette::model::factory_proposal::ProposalPayload;
use claudette::model::{FactoryStatus, Recipe, Repository, RepositoryInputField, WorkspaceStatus};
use claudette::scheduling::{ScheduleTarget, cron_to_human, resume_fire_time};
use claudette::workflow::catalog::{Expected, WorkflowCatalogError};

use super::{
    AppChatPendingPermission, AppChatPendingQuestion, AppChatState, emit_state_updated, now_rfc3339,
};
use crate::commands::scheduling::{
    DispatchOptions, dispatch_prompt_with, notify_schedules_changed,
};
use crate::state::AppState;

/// MCP bridge sink attached exclusively to the ephemeral Claudette Chat agent.
pub struct AppChatBridgeSink {
    pub app: AppHandle,
    pub db_path: PathBuf,
}

impl Sink for AppChatBridgeSink {
    fn handle(
        &self,
        payload: BridgePayload,
    ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
        let app = self.app.clone();
        let db_path = self.db_path.clone();
        Box::pin(async move {
            match payload {
                BridgePayload::AppChatToolList => {
                    BridgeResponse::data("", Value::Array(tools::tool_definitions()))
                }
                BridgePayload::AskUser { questions } => handle_ask_user(&app, questions).await,
                BridgePayload::AppChatTool { name, arguments } => {
                    let state = app.state::<AppState>();
                    dispatch_app_chat_tool(Some(&app), &db_path, &state.app_chat, &name, arguments)
                        .await
                }
                _ => BridgeResponse::err("Tool not available in Claudette Chat."),
            }
        })
    }
}

/// Suspend the MCP `ask_user` tool call until the user answers via
/// `app_chat_submit_answer`, or fail cleanly if the chat is stopped or reset.
async fn handle_ask_user(app: &AppHandle, questions: Value) -> BridgeResponse {
    let tool_use_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = oneshot::channel::<Value>();
    let state = app.state::<AppState>();

    let snapshot = {
        let mut app_chat = state.app_chat.write().await;
        app_chat.status = "needs_attention".to_string();
        app_chat.pending_question = Some(AppChatPendingQuestion {
            tool_use_id: tool_use_id.clone(),
            questions,
            acp_method: None,
        });
        app_chat.pending_permission = Some(AppChatPendingPermission::Mcp {
            tool_use_id: tool_use_id.clone(),
            reply: tx,
        });
        app_chat.snapshot()
    };
    emit_state_updated(app, &snapshot);

    match rx.await {
        Ok(answers) => BridgeResponse::data("The user answered.", answers),
        Err(_) => {
            let cleared_snapshot = {
                let mut app_chat = state.app_chat.write().await;
                let matches_ours = app_chat
                    .pending_question
                    .as_ref()
                    .is_some_and(|q| q.tool_use_id == tool_use_id);
                if matches_ours {
                    app_chat.pending_question = None;
                    if app_chat
                        .pending_permission
                        .as_ref()
                        .is_some_and(|p| p.tool_use_id() == tool_use_id)
                    {
                        app_chat.pending_permission = None;
                    }
                    Some(app_chat.snapshot())
                } else {
                    None
                }
            };
            if let Some(snap) = cleared_snapshot {
                emit_state_updated(app, &snap);
            }
            BridgeResponse::err(
                "The question was cancelled because Claudette Chat was stopped or reset.",
            )
        }
    }
}

/// Core dispatcher for all 15 Claudette Chat `claudette_*` MCP tools.
///
/// Accepts `app: Option<&AppHandle>` so pure DB/state tools can be unit-tested
/// directly without booting a Tauri runtime.
pub(crate) async fn dispatch_app_chat_tool(
    app: Option<&AppHandle>,
    db_path: &Path,
    app_chat: &RwLock<AppChatState>,
    name: &str,
    arguments: Value,
) -> BridgeResponse {
    match name {
        tools::GET_CONTEXT => tool_get_context(db_path, app_chat).await,
        tools::LIST_REPOSITORIES => tool_list_repositories(db_path),
        tools::LIST_WORKSPACES => tool_list_workspaces(db_path, arguments),
        tools::LIST_ROUTINES => tool_list_routines(db_path, arguments),
        tools::LIST_FACTORIES => tool_list_factories(db_path, arguments),
        tools::LIST_RECIPES => tool_list_recipes(db_path),
        tools::LIST_WORKFLOWS => tool_list_workflows(db_path, arguments),
        tools::LIST_SETTINGS => tool_list_settings(db_path, arguments),
        tools::CREATE_WORKSPACE => tool_create_workspace(app, db_path, arguments).await,
        tools::SEND_PROMPT => tool_send_prompt(app, db_path, arguments).await,
        tools::CREATE_ROUTINE => tool_create_routine(app, db_path, arguments),
        tools::MANAGE_ROUTINE => tool_manage_routine(app, db_path, arguments).await,
        tools::VALIDATE_WORKFLOW => tool_validate_workflow(db_path, arguments),
        tools::SAVE_RECIPE_TEMPLATE => tool_save_recipe_template(db_path, arguments),
        tools::SAVE_WORKFLOW => tool_save_workflow(db_path, arguments),
        tools::PROPOSE_FACTORY => tool_propose_factory(app, db_path, app_chat, arguments).await,
        tools::UPDATE_SETTING => tool_update_setting(app, db_path, arguments).await,
        _ => BridgeResponse::err(format!("Unknown Claudette Chat tool: {name}")),
    }
}

fn open_db(db_path: &Path) -> Result<Database, BridgeResponse> {
    Database::open(db_path).map_err(|e| BridgeResponse::err(format!("open db: {e}")))
}

fn parse_args<T: serde::de::DeserializeOwned>(arguments: Value) -> Result<T, BridgeResponse> {
    let normalized = if arguments.is_null() {
        json!({})
    } else {
        arguments
    };
    serde_json::from_value(normalized)
        .map_err(|e| BridgeResponse::err(format!("invalid arguments: {e}")))
}

fn load_enabled_backends_summary(db: &Database) -> Vec<Value> {
    let configured: Vec<AgentBackendConfig> = db
        .get_app_setting("agent_backends_config")
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<Value>>(&raw).ok())
        .map(|items| {
            items
                .into_iter()
                .filter_map(|v| serde_json::from_value::<AgentBackendConfig>(v).ok())
                .collect::<Vec<_>>()
        })
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| vec![AgentBackendConfig::builtin_anthropic()]);

    configured
        .into_iter()
        .filter(|b| b.enabled)
        .map(|b| {
            json!({
                "id": b.id,
                "label": b.label,
                "kind": b.kind,
                "default_model": b.default_model,
            })
        })
        .collect()
}

fn default_repository_inputs(repo: &Repository) -> Option<HashMap<String, String>> {
    let schema = repo.required_inputs.as_ref()?;
    if schema.is_empty() {
        return None;
    }
    let mut map = HashMap::new();
    for field in schema {
        match field {
            RepositoryInputField::Boolean { key, default, .. } => {
                map.insert(
                    key.clone(),
                    if default.unwrap_or(false) {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    },
                );
            }
            RepositoryInputField::String { key, default, .. } => {
                if let Some(val) = default {
                    map.insert(key.clone(), val.clone());
                }
            }
            RepositoryInputField::Number { key, default, .. } => {
                if let Some(val) = default {
                    map.insert(key.clone(), val.to_string());
                }
            }
        }
    }
    Some(map)
}

// ---------------------------------------------------------------------------
// 1. claudette_get_context
// ---------------------------------------------------------------------------

async fn tool_get_context(db_path: &Path, app_chat: &RwLock<AppChatState>) -> BridgeResponse {
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };

    let last_context = app_chat.read().await.last_context.clone();
    let repos = db.list_repositories().unwrap_or_default();
    let workspaces = db.list_workspaces().unwrap_or_default();
    let active_workspaces: Vec<_> = workspaces
        .iter()
        .filter(|w| w.status == WorkspaceStatus::Active)
        .collect();
    let factories = db.list_factories().unwrap_or_default();
    let active_factories: Vec<_> = factories
        .iter()
        .filter(|f| matches!(f.status, FactoryStatus::Active | FactoryStatus::Paused))
        .collect();
    let routines = db.list_agent_scheduled_tasks().unwrap_or_default();
    let active_routines_count = routines.iter().filter(|r| r.enabled).count();
    let enabled_backends = load_enabled_backends_summary(&db);

    BridgeResponse::data(
        "Loaded current Claudette context.",
        json!({
            "active_context": last_context,
            "counts": {
                "repositories": repos.len(),
                "active_workspaces": active_workspaces.len(),
                "total_workspaces": workspaces.len(),
                "active_factories": active_factories.len(),
                "total_factories": factories.len(),
                "routines": routines.len(),
                "active_routines": active_routines_count,
                "enabled_agent_backends": enabled_backends.len(),
            },
            "repositories": repos.iter().map(|r| json!({
                "id": r.id,
                "name": r.name,
                "path": r.path,
            })).collect::<Vec<_>>(),
            "active_workspaces": active_workspaces.iter().map(|w| json!({
                "id": w.id,
                "repository_id": w.repository_id,
                "name": w.name,
                "branch_name": w.branch_name,
            })).collect::<Vec<_>>(),
            "active_factories": active_factories.iter().map(|f| json!({
                "id": f.id,
                "repository_id": f.repository_id,
                "name": f.name,
                "status": f.status.as_str(),
            })).collect::<Vec<_>>(),
            "enabled_agent_backends": enabled_backends,
        }),
    )
}

// ---------------------------------------------------------------------------
// 2. claudette_list_repositories
// ---------------------------------------------------------------------------

fn tool_list_repositories(db_path: &Path) -> BridgeResponse {
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let repos = match db.list_repositories() {
        Ok(r) => r,
        Err(e) => return BridgeResponse::err(format!("list repositories: {e}")),
    };
    let items: Vec<Value> = repos
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "path": r.path,
                "base_branch": r.base_branch,
                "default_remote": r.default_remote,
                "required_inputs": r.required_inputs,
            })
        })
        .collect();
    BridgeResponse::data(
        format!("Found {} registered repository(ies).", items.len()),
        json!({ "repositories": items }),
    )
}

// ---------------------------------------------------------------------------
// 3. claudette_list_workspaces
// ---------------------------------------------------------------------------

fn tool_list_workspaces(db_path: &Path, arguments: Value) -> BridgeResponse {
    let args: ListWorkspacesArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let workspaces = match db.list_workspaces() {
        Ok(w) => w,
        Err(e) => return BridgeResponse::err(format!("list workspaces: {e}")),
    };
    let items: Vec<Value> = workspaces
        .into_iter()
        .filter(|w| args.include_archived || w.status == WorkspaceStatus::Active)
        .filter(|w| {
            args.repository_id
                .as_deref()
                .is_none_or(|rid| w.repository_id == rid)
        })
        .map(|w| {
            let sessions = db
                .list_chat_sessions_for_workspace(&w.id, false)
                .unwrap_or_default();
            let default_session_id = sessions.first().map(|s| s.id.clone());
            json!({
                "id": w.id,
                "repository_id": w.repository_id,
                "name": w.name,
                "branch_name": w.branch_name,
                "status": w.status.as_str(),
                "worktree_path": w.worktree_path,
                "sleeping": w.sleeping,
                "created_at": w.created_at,
                "default_session_id": default_session_id,
                "session_count": sessions.len(),
            })
        })
        .collect();
    BridgeResponse::data(
        format!("Found {} workspace(s).", items.len()),
        json!({ "workspaces": items }),
    )
}

// ---------------------------------------------------------------------------
// 4. claudette_list_routines
// ---------------------------------------------------------------------------

fn tool_list_routines(db_path: &Path, arguments: Value) -> BridgeResponse {
    let args: ListRoutinesArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let tasks = match db.list_agent_scheduled_tasks() {
        Ok(t) => t,
        Err(e) => return BridgeResponse::err(format!("list routines: {e}")),
    };
    let items: Vec<Value> = tasks
        .into_iter()
        .filter(|t| {
            args.repository_id
                .as_deref()
                .is_none_or(|rid| t.repository_id == rid)
        })
        .filter(|t| {
            args.workspace_id
                .as_deref()
                .is_none_or(|wid| t.workspace_id.as_deref() == Some(wid))
        })
        .map(|t| {
            let human_schedule = t.cron_expr.as_deref().map(cron_to_human);
            let mut val = serde_json::to_value(&t).unwrap_or(Value::Null);
            if let Some(obj) = val.as_object_mut() {
                obj.insert("human_schedule".to_string(), json!(human_schedule));
            }
            val
        })
        .collect();
    BridgeResponse::data(
        format!("Found {} scheduled routine(s).", items.len()),
        json!({ "routines": items }),
    )
}

// ---------------------------------------------------------------------------
// 5. claudette_list_factories
// ---------------------------------------------------------------------------

fn tool_list_factories(db_path: &Path, arguments: Value) -> BridgeResponse {
    let args: ListFactoriesArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let factories = match db.list_factories() {
        Ok(f) => f,
        Err(e) => return BridgeResponse::err(format!("list factories: {e}")),
    };
    let items: Vec<Value> = factories
        .into_iter()
        .filter(|f| {
            args.repository_id
                .as_deref()
                .is_none_or(|rid| f.repository_id == rid)
        })
        .filter(|f| {
            args.status
                .as_deref()
                .is_none_or(|st| f.status.as_str().eq_ignore_ascii_case(st))
        })
        .map(|f| {
            let tasks = db.list_factory_tasks(&f.id).unwrap_or_default();
            let mut stage_counts: HashMap<String, usize> = HashMap::new();
            for t in &tasks {
                *stage_counts
                    .entry(t.stage.as_str().to_string())
                    .or_insert(0) += 1;
            }
            json!({
                "id": f.id,
                "repository_id": f.repository_id,
                "lead_workspace_id": f.lead_workspace_id,
                "name": f.name,
                "goal": f.goal,
                "status": f.status.as_str(),
                "max_workers": f.max_workers,
                "budget_usd": f.budget_usd,
                "has_workflow_lua": f.recipe.workflow_lua.as_deref().is_some_and(|s| !s.trim().is_empty()),
                "task_count": tasks.len(),
                "task_counts_by_stage": stage_counts,
                "created_at": f.created_at,
            })
        })
        .collect();
    BridgeResponse::data(
        format!("Found {} factory(ies).", items.len()),
        json!({ "factories": items }),
    )
}

// ---------------------------------------------------------------------------
// 6. claudette_list_recipes
// ---------------------------------------------------------------------------

fn recipe_template_json(name: &str, recipe: &Recipe, builtin: bool) -> Value {
    let lua = recipe
        .workflow_lua
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let lua_preview = lua.map(|src| {
        let preview: String = src.chars().take(400).collect();
        if src.chars().count() > 400 {
            format!("{preview}...")
        } else {
            preview
        }
    });
    json!({
        "name": name,
        "builtin": builtin,
        "roles_count": recipe.roles.len(),
        "role_ids": recipe.roles.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        "guidance": recipe.guidance,
        "has_workflow_lua": lua.is_some(),
        "workflow_lua_preview": lua_preview,
    })
}

fn tool_list_recipes(db_path: &Path) -> BridgeResponse {
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let saved = match recipe::load_recipe_templates(&db) {
        Ok(t) => t,
        Err(e) => return BridgeResponse::err(format!("load recipe templates: {e}")),
    };
    let mut items: Vec<Value> = saved
        .iter()
        .map(|t| recipe_template_json(&t.name, &t.recipe, false))
        .collect();
    for builtin in templates::builtin_templates() {
        items.push(recipe_template_json(&builtin.name, &builtin.recipe, true));
    }
    BridgeResponse::data(
        format!("Found {} recipe template(s).", items.len()),
        json!({ "recipes": items }),
    )
}

// ---------------------------------------------------------------------------
// 7. claudette_list_settings
// ---------------------------------------------------------------------------

fn tool_list_settings(db_path: &Path, arguments: Value) -> BridgeResponse {
    let args: ListSettingsArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let mut settings = settings_registry::snapshot_settings(&db);
    if let Some(cat) = args
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        settings.retain(|s| s.category.eq_ignore_ascii_case(cat));
    }
    BridgeResponse::data(
        format!("Listed {} setting(s).", settings.len()),
        json!({
            "count": settings.len(),
            "settings": settings,
        }),
    )
}

// ---------------------------------------------------------------------------
// 8. claudette_create_workspace
// ---------------------------------------------------------------------------

async fn tool_create_workspace(
    app: Option<&AppHandle>,
    db_path: &Path,
    arguments: Value,
) -> BridgeResponse {
    let args: CreateWorkspaceArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if let Err(err) = args.validate() {
        return BridgeResponse::err(err);
    }
    let Some(app) = app else {
        return BridgeResponse::err(
            "Creating a workspace requires the running Claudette desktop app.",
        );
    };

    let input_values = {
        let db = match open_db(db_path) {
            Ok(db) => db,
            Err(resp) => return resp,
        };
        let repo = match db.get_repository(&args.repository_id) {
            Ok(Some(r)) => r,
            Ok(None) => {
                return BridgeResponse::err(format!(
                    "Repository not found: {}",
                    args.repository_id
                ));
            }
            Err(e) => return BridgeResponse::err(format!("get repository: {e}")),
        };
        default_repository_inputs(&repo)
    };

    let (ws_name, preserve_supplied_name) = match args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(name) => (name.to_string(), true),
        None => (
            claudette::names::NameGenerator::new().generate().slug(),
            false,
        ),
    };

    let state = app.state::<AppState>();
    let created = match crate::commands::workspace::create_workspace_inner(
        &args.repository_id,
        &ws_name,
        false,
        preserve_supplied_name,
        input_values,
        args.base_branch.as_deref(),
        args.branch.as_deref(),
        false,
        None,
        app,
        state.inner(),
    )
    .await
    {
        Ok(c) => c,
        Err(e) => return BridgeResponse::err(format!("create workspace failed: {e}")),
    };

    let mut initial_prompt_sent = false;
    if let Some(prompt) = args
        .initial_prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let session = Database::open(&state.db_path).ok().and_then(|db| {
            db.get_chat_session(&created.default_session_id)
                .ok()
                .flatten()
        });
        if let Err(e) = dispatch_prompt_with(
            app.clone(),
            created.default_session_id.clone(),
            prompt.to_string(),
            DispatchOptions {
                announce_session: session,
                ..DispatchOptions::default()
            },
        )
        .await
        {
            return BridgeResponse::err(format!(
                "Workspace '{}' was created (id: {}), but sending initial_prompt failed: {e}",
                created.workspace.name, created.workspace.id
            ));
        }
        initial_prompt_sent = true;
    }

    BridgeResponse::data(
        format!(
            "Created workspace '{}' (id: {}).",
            created.workspace.name, created.workspace.id
        ),
        json!({
            "workspace": created.workspace,
            "default_session_id": created.default_session_id,
            "initial_prompt_sent": initial_prompt_sent,
        }),
    )
}

// ---------------------------------------------------------------------------
// 9. claudette_send_prompt
// ---------------------------------------------------------------------------

async fn tool_send_prompt(
    app: Option<&AppHandle>,
    db_path: &Path,
    arguments: Value,
) -> BridgeResponse {
    let args: SendPromptArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if let Err(err) = args.validate() {
        return BridgeResponse::err(err);
    }
    let Some(app) = app else {
        return BridgeResponse::err(
            "Sending a prompt to a workspace requires the running Claudette desktop app.",
        );
    };

    let (target_session_id, announce_session) = {
        let db = match open_db(db_path) {
            Ok(db) => db,
            Err(resp) => return resp,
        };
        let workspaces = match db.list_workspaces() {
            Ok(ws) => ws,
            Err(e) => return BridgeResponse::err(format!("list workspaces: {e}")),
        };
        if !workspaces.iter().any(|w| w.id == args.workspace_id) {
            return BridgeResponse::err(format!("Workspace not found: {}", args.workspace_id));
        }

        if args.new_session {
            match db.create_chat_session(&args.workspace_id) {
                Ok(session) => (session.id.clone(), Some(session)),
                Err(e) => return BridgeResponse::err(format!("create chat session: {e}")),
            }
        } else if let Some(sid) = args
            .chat_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match db.get_chat_session(sid) {
                Ok(Some(s)) if s.workspace_id == args.workspace_id => (s.id, None),
                Ok(Some(_)) => {
                    return BridgeResponse::err(format!(
                        "Chat session {sid} does not belong to workspace {}",
                        args.workspace_id
                    ));
                }
                Ok(None) => return BridgeResponse::err(format!("Chat session not found: {sid}")),
                Err(e) => return BridgeResponse::err(format!("get chat session: {e}")),
            }
        } else {
            let existing = db
                .list_chat_sessions_for_workspace(&args.workspace_id, false)
                .unwrap_or_default();
            if let Some(first) = existing.into_iter().next() {
                (first.id, None)
            } else {
                match db.create_chat_session(&args.workspace_id) {
                    Ok(session) => (session.id.clone(), Some(session)),
                    Err(e) => return BridgeResponse::err(format!("create chat session: {e}")),
                }
            }
        }
    };

    if let Err(e) = dispatch_prompt_with(
        app.clone(),
        target_session_id.clone(),
        args.prompt.trim().to_string(),
        DispatchOptions {
            backend_id: args.backend_id,
            model: args.model,
            announce_session,
            ..DispatchOptions::default()
        },
    )
    .await
    {
        return BridgeResponse::err(format!("send prompt failed: {e}"));
    }

    BridgeResponse::data(
        format!(
            "Dispatched prompt to workspace {} (session {}).",
            args.workspace_id, target_session_id
        ),
        json!({
            "workspace_id": args.workspace_id,
            "chat_session_id": target_session_id,
            "sent": true,
        }),
    )
}

// ---------------------------------------------------------------------------
// 10. claudette_create_routine
// ---------------------------------------------------------------------------

fn tool_create_routine(
    app: Option<&AppHandle>,
    db_path: &Path,
    arguments: Value,
) -> BridgeResponse {
    let args: CreateRoutineArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if let Err(err) = args.validate() {
        return BridgeResponse::err(err);
    }
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };

    let target = if args.create_new_workspace {
        let repo_id = args.repository_id.as_deref().unwrap_or("").trim();
        let repo = match db.get_repository(repo_id) {
            Ok(Some(r)) => r,
            Ok(None) => return BridgeResponse::err(format!("Repository not found: {repo_id}")),
            Err(e) => return BridgeResponse::err(format!("get repository: {e}")),
        };
        let defaults = default_repository_inputs(&repo);
        if let Err(err) =
            claudette::ops::workspace::validate_repository_inputs(&repo, defaults.as_ref())
        {
            return BridgeResponse::err(err);
        }
        ScheduleTarget::NewWorkspaceInRepository(repo_id.to_string())
    } else if args.create_new_session {
        let ws_id = args.workspace_id.as_deref().unwrap_or("").trim();
        ScheduleTarget::NewSessionInWorkspace(ws_id.to_string())
    } else if let Some(sid) = args
        .chat_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ScheduleTarget::Session(sid.to_string())
    } else if let Some(ws_id) = args
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let existing = db
            .list_chat_sessions_for_workspace(ws_id, false)
            .unwrap_or_default();
        if let Some(first) = existing.into_iter().next() {
            ScheduleTarget::Session(first.id)
        } else {
            ScheduleTarget::NewSessionInWorkspace(ws_id.to_string())
        }
    } else if let Some(repo_id) = args
        .repository_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ScheduleTarget::NewWorkspaceInRepository(repo_id.to_string())
    } else {
        return BridgeResponse::err(
            "specify at least one target: chat_session_id, workspace_id, or repository_id",
        );
    };

    let task = if let Some(cron_expr) = args
        .cron_expr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match db.create_agent_cron_task(
            &target,
            args.name.as_deref(),
            cron_expr,
            args.prompt.trim(),
            args.recurring,
            args.backend_id.as_deref(),
            args.model.as_deref(),
        ) {
            Ok(t) => t,
            Err(e) => return BridgeResponse::err(format!("create cron routine: {e}")),
        }
    } else {
        let ts = args.fire_at.as_deref().unwrap_or("").trim();
        let fire_at = match DateTime::parse_from_rfc3339(ts) {
            Ok(dt) => dt.with_timezone(&Utc),
            Err(e) => return BridgeResponse::err(format!("invalid fire_at timestamp: {e}")),
        };
        match db.create_agent_wakeup(
            &target,
            fire_at,
            args.prompt.trim(),
            args.name.as_deref(),
            args.backend_id.as_deref(),
            args.model.as_deref(),
        ) {
            Ok(t) => t,
            Err(e) => return BridgeResponse::err(format!("create wakeup: {e}")),
        }
    };

    if let Some(app) = app {
        notify_schedules_changed(app);
    }

    BridgeResponse::data(
        format!(
            "Created scheduled routine {} (id: {}).",
            task.name.as_deref().unwrap_or(&task.id),
            task.id
        ),
        serde_json::to_value(&task).unwrap_or(Value::Null),
    )
}

// ---------------------------------------------------------------------------
// 11. claudette_manage_routine
// ---------------------------------------------------------------------------

async fn tool_manage_routine(
    app: Option<&AppHandle>,
    db_path: &Path,
    arguments: Value,
) -> BridgeResponse {
    let args: ManageRoutineArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if let Err(err) = args.validate() {
        return BridgeResponse::err(err);
    }
    let id = args.routine_id.trim();

    match args.action {
        RoutineAction::Pause => {
            let db = match open_db(db_path) {
                Ok(db) => db,
                Err(resp) => return resp,
            };
            let task = match db.pause_agent_scheduled_task(id, Utc::now()) {
                Ok(Some(t)) => t,
                Ok(None) => {
                    return BridgeResponse::err(format!("Scheduled routine not found: {id}"));
                }
                Err(e) => return BridgeResponse::err(format!("pause routine: {e}")),
            };
            if let Some(app) = app {
                notify_schedules_changed(app);
            }
            BridgeResponse::data(
                format!("Paused routine {}.", task.id),
                serde_json::to_value(&task).unwrap_or(Value::Null),
            )
        }
        RoutineAction::Resume => {
            let db = match open_db(db_path) {
                Ok(db) => db,
                Err(resp) => return resp,
            };
            let task = match db.find_agent_scheduled_task(id) {
                Ok(Some(t)) => t,
                Ok(None) => {
                    return BridgeResponse::err(format!("Scheduled routine not found: {id}"));
                }
                Err(e) => return BridgeResponse::err(format!("find routine: {e}")),
            };
            let now = Utc::now();
            let next = match resume_fire_time(&task, now) {
                Ok(n) => n,
                Err(e) => return BridgeResponse::err(e),
            };
            let task = match db.resume_agent_scheduled_task(&task.id, next, now) {
                Ok(Some(t)) => t,
                Ok(None) => {
                    return BridgeResponse::err(format!("Scheduled routine not found: {id}"));
                }
                Err(e) => return BridgeResponse::err(format!("resume routine: {e}")),
            };
            if let Some(app) = app {
                notify_schedules_changed(app);
            }
            BridgeResponse::data(
                format!("Resumed routine {}.", task.id),
                serde_json::to_value(&task).unwrap_or(Value::Null),
            )
        }
        RoutineAction::Delete => {
            let db = match open_db(db_path) {
                Ok(db) => db,
                Err(resp) => return resp,
            };
            match db.delete_agent_scheduled_task(id) {
                Ok(0) => BridgeResponse::err(format!("Scheduled routine not found: {id}")),
                Ok(n) => {
                    if let Some(app) = app {
                        notify_schedules_changed(app);
                    }
                    BridgeResponse::data(
                        format!("Deleted {n} scheduled routine(s)."),
                        json!({ "deleted": n, "routine_id": id }),
                    )
                }
                Err(e) => BridgeResponse::err(format!("delete routine: {e}")),
            }
        }
        RoutineAction::RunNow => {
            let Some(app) = app else {
                return BridgeResponse::err(
                    "Running a routine immediately requires the running Claudette desktop app.",
                );
            };
            let task = {
                let db = match open_db(db_path) {
                    Ok(db) => db,
                    Err(resp) => return resp,
                };
                match db
                    .list_agent_scheduled_tasks()
                    .map_err(|e| e.to_string())
                    .map(|list| {
                        list.into_iter()
                            .find(|t| t.id == id || t.name.as_deref() == Some(id))
                    }) {
                    Ok(Some(t)) => t,
                    Ok(None) => {
                        return BridgeResponse::err(format!("Scheduled routine not found: {id}"));
                    }
                    Err(e) => return BridgeResponse::err(format!("find routine: {e}")),
                }
            };
            let task_id = task.id.clone();
            let res =
                crate::commands::scheduling::dispatch_task_prompt(app.clone(), task, "manual")
                    .await;
            notify_schedules_changed(app);
            match res {
                Ok(()) => BridgeResponse::data(
                    format!("Triggered routine {task_id}."),
                    json!({ "routine_id": task_id, "triggered": true }),
                ),
                Err(e) => BridgeResponse::err(format!("run routine failed: {e}")),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 12. claudette_validate_workflow
// ---------------------------------------------------------------------------

fn extract_simulation_inputs(arguments: &Value) -> Result<Vec<WorkflowSimulationInput>, String> {
    if let Some(sims) = arguments.get("simulations").filter(|v| !v.is_null()) {
        return serde_json::from_value::<Vec<WorkflowSimulationInput>>(sims.clone())
            .map_err(|e| format!("invalid simulations array: {e}"));
    }
    if let Some(scenario) = arguments.get("scenario").filter(|v| !v.is_null()) {
        if scenario.is_array() {
            return serde_json::from_value::<Vec<WorkflowSimulationInput>>(scenario.clone())
                .map_err(|e| format!("invalid scenario array: {e}"));
        }
        if let Some(nested) = scenario.get("simulations").filter(|v| v.is_array()) {
            return serde_json::from_value::<Vec<WorkflowSimulationInput>>(nested.clone())
                .map_err(|e| format!("invalid scenario.simulations array: {e}"));
        }
        let one = serde_json::from_value::<WorkflowSimulationInput>(scenario.clone())
            .map_err(|e| format!("invalid scenario object: {e}"))?;
        return Ok(vec![one]);
    }
    Ok(Vec::new())
}

fn recipe_summary_json(recipe: &Recipe) -> Value {
    json!({
        "roles_count": recipe.roles.len(),
        "roles": recipe.roles.iter().map(|r| json!({
            "id": r.id,
            "kind": r.kind,
            "agents_count": r.agents.len(),
        })).collect::<Vec<_>>(),
        "guidance": recipe.guidance,
    })
}

fn tool_validate_workflow(db_path: &Path, arguments: Value) -> BridgeResponse {
    let args: ValidateWorkflowArgs = match parse_args(arguments.clone()) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if let Err(err) = args.validate() {
        return BridgeResponse::err(err);
    }

    let sim_inputs = match extract_simulation_inputs(&arguments) {
        Ok(s) => s,
        Err(err) => return BridgeResponse::err(err),
    };

    // Resolve optional base recipe from template name or fall back to default.
    let base_recipe = arguments
        .get("base_recipe_template")
        .and_then(Value::as_str)
        .and_then(|tpl| {
            Database::open(db_path)
                .ok()
                .and_then(|db| super::find_recipe_template(&db, tpl).ok())
        })
        .unwrap_or_else(recipe::default_recipe);

    let summary = match validate_lua_workflow(&args.lua_source, Some(&base_recipe)) {
        Ok(s) => s,
        Err(err) => {
            return BridgeResponse::data(
                format!("Lua workflow validation failed: {err}"),
                json!({
                    "valid": false,
                    "hooks": [],
                    "has_static_roles": false,
                    "recipe_summary": Value::Null,
                    "simulations": [],
                    "errors": [err.to_string()],
                }),
            );
        }
    };

    let recipe_summary = summary.recipe.as_ref().map(recipe_summary_json);
    if sim_inputs.is_empty() {
        return BridgeResponse::data(
            "Lua workflow is valid.",
            json!({
                "valid": true,
                "hooks": summary.hooks,
                "has_static_roles": summary.has_static_roles,
                "recipe_summary": recipe_summary,
                "simulations": [],
                "errors": [],
            }),
        );
    }

    match simulate_lua_workflow(&args.lua_source, Some(&base_recipe), &sim_inputs) {
        Ok(simulations) => BridgeResponse::data(
            format!(
                "Lua workflow is valid ({} simulation scenario(s) succeeded).",
                simulations.len()
            ),
            json!({
                "valid": true,
                "hooks": summary.hooks,
                "has_static_roles": summary.has_static_roles,
                "recipe_summary": recipe_summary,
                "simulations": simulations,
                "errors": [],
            }),
        ),
        Err(err) => BridgeResponse::data(
            format!("Lua workflow simulation failed: {err}"),
            json!({
                "valid": false,
                "hooks": summary.hooks,
                "has_static_roles": summary.has_static_roles,
                "recipe_summary": recipe_summary,
                "simulations": [],
                "errors": [err.to_string()],
            }),
        ),
    }
}

// ---------------------------------------------------------------------------
// 13. claudette_save_recipe_template
// ---------------------------------------------------------------------------

fn tool_save_recipe_template(db_path: &Path, arguments: Value) -> BridgeResponse {
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };

    let has_recipe = arguments.get("recipe").is_some_and(|v| !v.is_null());

    let (name, recipe) = if has_recipe {
        let args: SaveRecipeTemplateArgs = match parse_args(arguments) {
            Ok(a) => a,
            Err(resp) => return resp,
        };
        if let Err(err) = args.validate() {
            return BridgeResponse::err(err);
        }
        let mut recipe = args.recipe;
        if let Some(src) = args
            .workflow_lua
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Err(err) = validate_lua_workflow(src, Some(&recipe)) {
                return BridgeResponse::err(format!("workflow_lua is invalid: {err}"));
            }
            if let Err(err) = lua_settings::attach_under(&mut recipe, src) {
                return BridgeResponse::err(format!("workflow_lua is invalid: {err}"));
            }
        }
        (args.name, recipe)
    } else {
        // Convenience path: allow saving directly from a validated Lua workflow
        // script with static roles (or hook-only attached to the default recipe).
        let name = match arguments
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(n) => n.to_string(),
            None => return BridgeResponse::err("name must not be empty"),
        };
        let src = match arguments
            .get("workflow_lua")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => return BridgeResponse::err("provide either recipe or workflow_lua"),
        };
        let summary = match validate_lua_workflow(&src, None) {
            Ok(s) => s,
            Err(err) => return BridgeResponse::err(format!("workflow_lua is invalid: {err}")),
        };
        let mut recipe = summary.recipe.unwrap_or_else(recipe::default_recipe);
        if let Err(err) = lua_settings::attach(&mut recipe, &src) {
            return BridgeResponse::err(format!("workflow_lua is invalid: {err}"));
        }
        (name, recipe)
    };

    if let Some(src) = recipe
        .workflow_lua
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Err(err) = lua_workflow::validate_lua_workflow(src, Some(&recipe))
    {
        return BridgeResponse::err(format!("workflow_lua is invalid: {err}"));
    }
    let unused = lua_settings::unused_in(&recipe);
    if !unused.is_empty() {
        return BridgeResponse::err(lua_settings::unused_message(&unused));
    }

    let has_workflow_lua = recipe
        .workflow_lua
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    match templates::save_template(&db, &name, recipe) {
        Ok(list) => BridgeResponse::data(
            format!("Saved recipe template {name:?}."),
            json!({
                "saved": true,
                "name": name.trim(),
                "template_count": list.len(),
                "has_workflow_lua": has_workflow_lua,
            }),
        ),
        Err(err) => BridgeResponse::err(err.to_string()),
    }
}

fn tool_list_workflows(db_path: &Path, arguments: Value) -> BridgeResponse {
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let repo_id = arguments
        .get("repository_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match claudette::workflow::catalog::list(&db, repo_id) {
        Ok(list) => {
            let count = list.workflows.len();
            BridgeResponse::data(
                format!("Found {count} workflow definition(s)."),
                serde_json::to_value(list).unwrap_or_else(|_| json!({})),
            )
        }
        Err(err) => BridgeResponse::err(err.to_string()),
    }
}

fn tool_save_workflow(db_path: &Path, arguments: Value) -> BridgeResponse {
    let db = match open_db(db_path) {
        Ok(db) => db,
        Err(resp) => return resp,
    };
    let def_val = match arguments.get("definition") {
        Some(v) if v.is_object() => v.clone(),
        _ => return BridgeResponse::err("definition must be a workflow JSON object"),
    };
    let def: claudette::workflow::format::Definition = match serde_json::from_value(def_val) {
        Ok(d) => d,
        Err(err) => return BridgeResponse::err(format!("invalid workflow definition: {err}")),
    };
    let issues = claudette::workflow::catalog::validate_definition(&def);
    if !issues.is_empty() {
        let msgs: Vec<String> = issues.iter().map(ToString::to_string).collect();
        return BridgeResponse::err(format!("workflow failed validation: {}", msgs.join("; ")));
    }
    let step_count = def.step_count();
    let steps = if step_count == 1 { "step" } else { "steps" };
    // An empty one is a model's way to leave it out.
    let base_revision = arguments
        .get("base_revision")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let expected = match base_revision {
        Some(revision) => Expected::Revision(revision),
        None => Expected::Nothing,
    };
    match claudette::workflow::catalog::save(&db, &def.id, expected, &def) {
        Ok(revision) => BridgeResponse::data(
            format!(
                "Saved workflow {:?} ({step_count} {steps}). View or edit it on the Workflows page (in the sidebar).",
                def.id
            ),
            json!({
                "saved": true,
                "id": def.id,
                "step_count": step_count,
                "revision": revision,
            }),
        ),
        Err(WorkflowCatalogError::Changed(id)) => BridgeResponse::err(format!(
            "not saved: your workflow {id:?} is not the version base_revision names, or \
             base_revision is missing. Read it with {}, keep its changes, and save again with its \
             revision",
            tools::LIST_WORKFLOWS
        )),
        Err(err) => BridgeResponse::err(err.to_string()),
    }
}

// ---------------------------------------------------------------------------
// 14. claudette_propose_factory
// ---------------------------------------------------------------------------

async fn tool_propose_factory(
    app: Option<&AppHandle>,
    db_path: &Path,
    app_chat: &RwLock<AppChatState>,
    arguments: Value,
) -> BridgeResponse {
    let args: ProposeFactoryArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if let Err(err) = args.validate() {
        return BridgeResponse::err(err);
    }

    let repo = {
        let db = match open_db(db_path) {
            Ok(db) => db,
            Err(resp) => return resp,
        };
        match db.get_repository(&args.repository_id) {
            Ok(Some(r)) => r,
            Ok(None) => {
                return BridgeResponse::err(format!(
                    "Repository not found: {}",
                    args.repository_id
                ));
            }
            Err(e) => return BridgeResponse::err(format!("get repository: {e}")),
        }
    };

    let payload = ProposalPayload {
        goal: args.goal.clone(),
        name: args.name.clone(),
        tasks: args.tasks.clone(),
        reason: args.reason.clone(),
        max_workers: args.max_workers,
    };
    if let Err(err) = proposal::validate_payload(&payload) {
        return BridgeResponse::err(err.to_string());
    }

    if let Some(src) = args
        .workflow_lua
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let base = recipe::default_recipe();
        if let Err(err) = validate_lua_workflow(src, Some(&base)) {
            return BridgeResponse::err(format!("workflow_lua is invalid: {err}"));
        }
    }

    let proposal_id = uuid::Uuid::new_v4().to_string();
    let proposal_record = AppChatFactoryProposal {
        id: proposal_id.clone(),
        repository_id: repo.id,
        repository_name: repo.name,
        name: args.name,
        goal: args.goal,
        reason: args.reason,
        max_workers: args.max_workers,
        tasks: args.tasks,
        recipe_template: args.recipe_template,
        workflow_lua: args.workflow_lua,
        status: "open".to_string(),
        factory_id: None,
        created_at: now_rfc3339(),
    };

    let snapshot = {
        let mut guard = app_chat.write().await;
        guard.proposals.push(proposal_record);
        guard.snapshot()
    };
    if let Some(app) = app {
        emit_state_updated(app, &snapshot);
    }

    let msg = "Proposal card shown to the user for confirmation. Nothing has started yet.";
    BridgeResponse::data(
        msg,
        json!({
            "proposal_id": proposal_id,
            "message": msg,
        }),
    )
}

// ---------------------------------------------------------------------------
// 15. claudette_update_setting
// ---------------------------------------------------------------------------

async fn tool_update_setting(
    app: Option<&AppHandle>,
    db_path: &Path,
    arguments: Value,
) -> BridgeResponse {
    let args: UpdateSettingArgs = match parse_args(arguments) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let normalized = match args.validate() {
        Ok(v) => v,
        Err(err) => return BridgeResponse::err(err),
    };

    if let Some(app) = app {
        let state = app.state::<AppState>();
        if let Err(err) = crate::commands::settings::set_app_setting_inner(
            args.key.clone(),
            normalized.clone(),
            app,
            state.inner(),
        )
        .await
        {
            return BridgeResponse::err(err);
        }
    } else {
        // Unit-test path without a Tauri runtime: persist directly to SQLite.
        let db = match open_db(db_path) {
            Ok(db) => db,
            Err(resp) => return resp,
        };
        if let Err(err) = db.set_app_setting(&args.key, &normalized) {
            return BridgeResponse::err(format!("set_app_setting: {err}"));
        }
    }

    BridgeResponse::data(
        format!("Updated setting {} to {:?}.", args.key, normalized),
        json!({
            "key": args.key,
            "value": normalized,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn setup_fixture() -> (tempfile::TempDir, PathBuf, RwLock<AppChatState>) {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let repo_dir = dir.path().join("repo-a");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&Repository {
            id: "repo-1".to_string(),
            name: "alpha".to_string(),
            path: repo_dir.to_string_lossy().into_owned(),
            path_slug: "alpha".to_string(),
            icon: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".to_string()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();

        (dir, db_path, RwLock::new(AppChatState::default()))
    }

    #[tokio::test]
    async fn list_and_update_settings_enforces_registry_and_persists() {
        let (_dir, db_path, app_chat) = setup_fixture();

        let list = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::LIST_SETTINGS,
            json!({ "category": "appearance" }),
        )
        .await;
        assert!(list.ok);
        let items = list.data.unwrap()["settings"].as_array().unwrap().clone();
        assert!(!items.is_empty());
        assert!(items.iter().all(|s| s["category"] == "appearance"));

        // Valid update normalizes and persists.
        let updated = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::UPDATE_SETTING,
            json!({ "key": "theme_mode", "value": "LIGHT" }),
        )
        .await;
        assert!(updated.ok, "unexpected err: {:?}", updated.error);
        assert_eq!(updated.data.as_ref().unwrap()["value"], "light");

        let db = Database::open(&db_path).unwrap();
        assert_eq!(
            db.get_app_setting("theme_mode").unwrap().as_deref(),
            Some("light")
        );

        // Forbidden / unknown keys fail closed.
        let forbidden = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::UPDATE_SETTING,
            json!({ "key": "notification_command", "value": "rm -rf /" }),
        )
        .await;
        assert!(!forbidden.ok);

        // Out-of-range integer fails closed.
        let bad_int = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::UPDATE_SETTING,
            json!({ "key": "ui_font_size", "value": "99" }),
        )
        .await;
        assert!(!bad_int.ok);
    }

    #[tokio::test]
    async fn validate_workflow_and_save_recipe_template() {
        let (_dir, db_path, app_chat) = setup_fixture();

        let lua_src = r#"
return {
    select_worker = function(ctx)
        if ctx.task.risk == "risky" then
            return { model = "opus", reason = "high risk" }
        end
        return { model = "sonnet", reason = "routine" }
    end,
}
"#;
        let validated = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::VALIDATE_WORKFLOW,
            json!({
                "lua_source": lua_src,
                "simulations": [
                    {
                        "name": "risky-task",
                        "select_worker": {
                            "task": { "id": "t1", "title": "Auth", "risk": "risky" }
                        }
                    }
                ]
            }),
        )
        .await;
        assert!(validated.ok);
        let data = validated.data.unwrap();
        assert_eq!(data["valid"], true);
        assert_eq!(data["hooks"], json!(["select_worker"]));
        assert_eq!(data["simulations"][0]["worker_decision"]["model"], "opus");

        // Invalid Lua reports valid=false with structured errors.
        let invalid = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::VALIDATE_WORKFLOW,
            json!({ "lua_source": "return { bad_key = 123 }" }),
        )
        .await;
        assert!(invalid.ok);
        let bad_data = invalid.data.unwrap();
        assert_eq!(bad_data["valid"], false);
        assert!(!bad_data["errors"].as_array().unwrap().is_empty());

        // Save recipe template with validated Lua workflow.
        let base = recipe::default_recipe();
        let saved = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::SAVE_RECIPE_TEMPLATE,
            json!({
                "name": "Risk-Aware",
                "recipe": base,
                "workflow_lua": lua_src
            }),
        )
        .await;
        assert!(saved.ok, "save failed: {:?}", saved.error);
        assert_eq!(saved.data.as_ref().unwrap()["has_workflow_lua"], true);

        let listed =
            dispatch_app_chat_tool(None, &db_path, &app_chat, tools::LIST_RECIPES, json!({})).await;
        assert!(listed.ok);
        let recipes = listed.data.unwrap()["recipes"].as_array().unwrap().clone();
        assert!(
            recipes
                .iter()
                .any(|r| r["name"] == "Risk-Aware" && r["has_workflow_lua"] == true)
        );
    }

    /// Chat replaces a workflow only in the version it read.
    #[tokio::test]
    async fn save_workflow_never_replaces_a_version_it_did_not_read() {
        let (_dir, db_path, app_chat) = setup_fixture();
        let db = Database::open(&db_path).unwrap();
        let mut def = claudette::workflow::catalog::builtin_workflows().remove(0);
        def.id = "mine".into();
        let save = |retry: u32, base: Option<&Value>| {
            let mut definition = def.clone();
            definition.defaults.failed.retry = retry;
            let args = json!({ "definition": definition, "base_revision": base });
            dispatch_app_chat_tool(None, &db_path, &app_chat, tools::SAVE_WORKFLOW, args)
        };
        let retries = || {
            let listed = claudette::workflow::catalog::get(&db, None, "mine").unwrap();
            listed.definition.unwrap().defaults.failed.retry
        };
        // An empty revision is none: it creates, but replaces nothing.
        let empty = json!(" ");
        let first = save(1, Some(&empty)).await.data.unwrap();
        for none in [None, Some(&empty)] {
            let refused = save(9, none).await.error.unwrap();
            assert!(refused.contains("base_revision"), "{refused}");
        }
        // The revision of a version replaced since.
        assert!(save(2, Some(&first["revision"])).await.ok);
        assert!(!save(9, Some(&first["revision"])).await.ok);
        assert_eq!(retries(), 2);
    }

    /// A template keeps the guidance and roles its script sets, or is refused.
    #[tokio::test]
    async fn a_saved_template_uses_what_its_lua_policy_sets() {
        let (_dir, db_path, app_chat) = setup_fixture();
        let save = |arguments: Value| {
            dispatch_app_chat_tool(
                None,
                &db_path,
                &app_chat,
                tools::SAVE_RECIPE_TEMPLATE,
                arguments,
            )
        };
        let lua = r#"return { guidance = "From Lua", select_worker = function() end }"#;
        let mut recipe = recipe::default_recipe();
        recipe.guidance = "Mine".into();
        let differs = save(json!({ "name": "A", "recipe": recipe, "workflow_lua": lua })).await;
        assert!(differs.error.unwrap().contains("sets guidance"));
        recipe.guidance = String::new();
        let filled = save(json!({ "name": "B", "recipe": recipe, "workflow_lua": lua })).await;
        assert!(filled.ok, "{:?}", filled.error);
        let script_only = save(json!({ "name": "C", "workflow_lua": lua })).await;
        assert!(script_only.ok, "{:?}", script_only.error);

        let db = Database::open(&db_path).unwrap();
        for saved in recipe::load_recipe_templates(&db).unwrap() {
            assert_eq!(saved.recipe.guidance, "From Lua", "{}", saved.name);
        }
    }

    #[tokio::test]
    async fn propose_factory_stores_open_proposal_and_rejects_bad_inputs() {
        let (_dir, db_path, app_chat) = setup_fixture();

        let resp = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::PROPOSE_FACTORY,
            json!({
                "repository_id": "repo-1",
                "name": "Parallel Cleanup",
                "goal": "Clean up three modules",
                "reason": "Three independent targets.",
                "max_workers": 2,
                "tasks": [
                    { "title": "Module A", "spec": "Refactor A" },
                    { "title": "Module B", "spec": "Refactor B" }
                ]
            }),
        )
        .await;
        assert!(resp.ok, "propose failed: {:?}", resp.error);
        let proposal_id = resp.data.as_ref().unwrap()["proposal_id"]
            .as_str()
            .unwrap()
            .to_string();

        let proposals = app_chat.read().await.proposals.clone();
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].id, proposal_id);
        assert_eq!(proposals[0].status, "open");
        assert_eq!(proposals[0].repository_name, "alpha");

        // Unknown repository fails closed.
        let missing_repo = dispatch_app_chat_tool(
            None,
            &db_path,
            &app_chat,
            tools::PROPOSE_FACTORY,
            json!({
                "repository_id": "no-such-repo",
                "goal": "Goal",
                "reason": "Reason",
                "tasks": [{ "title": "T1" }]
            }),
        )
        .await;
        assert!(!missing_repo.ok);
    }

    #[test]
    fn ordinary_chat_bridge_sink_rejects_app_chat_payloads() {
        let list_resp =
            crate::agent_mcp_sink::reject_app_chat_payload(&BridgePayload::AppChatToolList);
        assert!(list_resp.ok);
        assert_eq!(list_resp.data, Some(json!([])));

        let call_resp =
            crate::agent_mcp_sink::reject_app_chat_payload(&BridgePayload::AppChatTool {
                name: tools::UPDATE_SETTING.to_string(),
                arguments: json!({ "key": "theme_mode", "value": "light" }),
            });
        assert!(!call_resp.ok);
        assert!(
            call_resp
                .error
                .as_deref()
                .is_some_and(|e| e.contains("Claudette Chat"))
        );
    }

    #[tokio::test]
    async fn save_workflow_keeps_titles_and_refuses_bad_ones() {
        let (_dir, db_path, app_chat) = setup_fixture();
        let save = |title: &'static str| {
            let definition = json!({
                "version": 1, "id": "mine", "title": title, "description": "Runs the tests.",
                "start": "checks",
                "steps": {
                    "checks": { "type": "command", "title": "Run the tests", "stage": "in_flight",
                        "run": ["make", "test"], "timeout_minutes": 30, "needs_approval": false,
                        "on": { "passed": "done", "failed": "done" } },
                    "done": { "type": "end", "stage": "done" }
                }
            });
            let args = json!({ "definition": definition });
            dispatch_app_chat_tool(None, &db_path, &app_chat, tools::SAVE_WORKFLOW, args)
        };
        let saved = save("Test it").await;
        assert!(saved.ok, "{:?}", saved.error);
        // The end step is not counted.
        assert!(saved.message.unwrap().contains("(1 step)."));
        assert_eq!(saved.data.unwrap()["step_count"], 1);
        let refused = save("Test\nit").await;
        assert!(refused.error.unwrap().contains("one line of plain text"));

        let db = Database::open(&db_path).unwrap();
        let listed = claudette::workflow::catalog::get(&db, None, "mine").unwrap();
        let stored = serde_json::to_value(listed.definition.unwrap()).unwrap();
        assert_eq!(stored["title"], "Test it");
        assert_eq!(stored["steps"]["checks"]["title"], "Run the tests");
        assert_eq!(stored["steps"]["checks"]["timeout_minutes"], 30);
    }
}
