//! MCP tool names, JSON schemas, and typed argument parsers for Claudette Chat.

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::Recipe;
use crate::model::factory_proposal::ProposedTask;

use super::settings_registry;

pub const GET_CONTEXT: &str = "claudette_get_context";
pub const LIST_REPOSITORIES: &str = "claudette_list_repositories";
pub const LIST_WORKSPACES: &str = "claudette_list_workspaces";
pub const LIST_ROUTINES: &str = "claudette_list_routines";
pub const LIST_FACTORIES: &str = "claudette_list_factories";
pub const LIST_RECIPES: &str = "claudette_list_recipes";
pub const LIST_WORKFLOWS: &str = "claudette_list_workflows";
pub const LIST_SETTINGS: &str = "claudette_list_settings";
pub const CREATE_WORKSPACE: &str = "claudette_create_workspace";
pub const SEND_PROMPT: &str = "claudette_send_prompt";
pub const CREATE_ROUTINE: &str = "claudette_create_routine";
pub const MANAGE_ROUTINE: &str = "claudette_manage_routine";
pub const VALIDATE_WORKFLOW: &str = "claudette_validate_workflow";
pub const SAVE_RECIPE_TEMPLATE: &str = "claudette_save_recipe_template";
pub const SAVE_WORKFLOW: &str = "claudette_save_workflow";
pub const PROPOSE_FACTORY: &str = "claudette_propose_factory";
pub const UPDATE_SETTING: &str = "claudette_update_setting";

/// Every Claudette Chat MCP tool name in stable listing order.
pub const ALL_TOOL_NAMES: &[&str] = &[
    GET_CONTEXT,
    LIST_REPOSITORIES,
    LIST_WORKSPACES,
    LIST_ROUTINES,
    LIST_FACTORIES,
    LIST_RECIPES,
    LIST_WORKFLOWS,
    LIST_SETTINGS,
    CREATE_WORKSPACE,
    SEND_PROMPT,
    CREATE_ROUTINE,
    MANAGE_ROUTINE,
    VALIDATE_WORKFLOW,
    SAVE_RECIPE_TEMPLATE,
    SAVE_WORKFLOW,
    PROPOSE_FACTORY,
    UPDATE_SETTING,
];

/// Returns `true` when `name` is one of the Claudette Chat `claudette_*` tools.
pub fn is_app_chat_tool(name: &str) -> bool {
    ALL_TOOL_NAMES.contains(&name)
}

/// MCP `tools/list` definitions for every Claudette Chat tool.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": GET_CONTEXT,
            "description": "Return the user's current Claudette UI context (active repository and active workspace, if any).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": LIST_REPOSITORIES,
            "description": "List all repositories registered in Claudette with their IDs, names, root paths, and default branches.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": LIST_WORKSPACES,
            "description": "List Claudette workspaces (git worktrees), optionally filtered to a single repository.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repository_id": {
                        "type": "string",
                        "description": "Optional repository ID to filter workspaces."
                    },
                    "include_archived": {
                        "type": "boolean",
                        "description": "Include archived workspaces when true (default false)."
                    }
                }
            }
        }),
        json!({
            "name": LIST_ROUTINES,
            "description": "List scheduled routines and wakeups in Claudette, optionally filtered by repository or workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repository_id": {
                        "type": "string",
                        "description": "Optional repository ID filter."
                    },
                    "workspace_id": {
                        "type": "string",
                        "description": "Optional workspace ID filter."
                    }
                }
            }
        }),
        json!({
            "name": LIST_FACTORIES,
            "description": "List software factories in Claudette, optionally filtered by repository or status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repository_id": {
                        "type": "string",
                        "description": "Optional repository ID filter."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["active", "paused", "completed", "archived"],
                        "description": "Optional factory status filter."
                    }
                }
            }
        }),
        json!({
            "name": LIST_RECIPES,
            "description": "List built-in and saved user factory recipe templates.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": LIST_WORKFLOWS,
            "description": "List app, built-in, and repository multi-step workflow definitions (and any repository Lua factory workflow policy).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repository_id": {
                        "type": "string",
                        "description": "Optional repository ID to include repository workflow files and Lua policy."
                    }
                }
            }
        }),
        json!({
            "name": LIST_SETTINGS,
            "description": "List user-configurable Claudette settings with their current values, defaults, types, and allowed values.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "description": "Optional category filter (e.g. appearance, agents, general, editor, documents, notifications, git, storage, experimental)."
                    }
                }
            }
        }),
        json!({
            "name": CREATE_WORKSPACE,
            "description": "Create a new git worktree workspace in a registered repository, optionally dispatching an initial prompt.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repository_id": {
                        "type": "string",
                        "description": "ID of the registered repository."
                    },
                    "name": {
                        "type": "string",
                        "description": "Optional human-readable workspace name."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Optional git branch name to create or check out."
                    },
                    "base_branch": {
                        "type": "string",
                        "description": "Optional base branch to branch from (defaults to the repository's default branch)."
                    },
                    "initial_prompt": {
                        "type": "string",
                        "description": "Optional first prompt to send once the workspace is created."
                    }
                },
                "required": ["repository_id"]
            }
        }),
        json!({
            "name": SEND_PROMPT,
            "description": "Send a prompt into an existing workspace chat session (or start a fresh chat session in that workspace).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": {
                        "type": "string",
                        "description": "Target workspace ID."
                    },
                    "prompt": {
                        "type": "string",
                        "description": "Prompt text to send."
                    },
                    "chat_session_id": {
                        "type": "string",
                        "description": "Optional existing chat session ID in the workspace."
                    },
                    "new_session": {
                        "type": "boolean",
                        "description": "When true, open a brand-new chat session in the workspace."
                    },
                    "backend_id": {
                        "type": "string",
                        "description": "Optional agent backend ID override."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional model ID override."
                    }
                },
                "required": ["workspace_id", "prompt"]
            }
        }),
        json!({
            "name": CREATE_ROUTINE,
            "description": "Create a scheduled routine (5-field local cron) or one-shot wakeup (RFC3339 timestamp) targeting a session, workspace, or fresh workspace per run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Optional descriptive name for the routine."
                    },
                    "prompt": {
                        "type": "string",
                        "description": "Prompt to send when the routine fires."
                    },
                    "cron_expr": {
                        "type": "string",
                        "description": "Standard 5-field cron expression in local time (mutually exclusive with fire_at)."
                    },
                    "fire_at": {
                        "type": "string",
                        "description": "RFC3339 timestamp for a one-shot wakeup (mutually exclusive with cron_expr)."
                    },
                    "recurring": {
                        "type": "boolean",
                        "description": "For cron routines: true (default) fires repeatedly; false disables after the first run."
                    },
                    "repository_id": {
                        "type": "string",
                        "description": "Target repository ID (required when create_new_workspace is true)."
                    },
                    "workspace_id": {
                        "type": "string",
                        "description": "Target workspace ID (when reusing a workspace or creating new sessions in it)."
                    },
                    "chat_session_id": {
                        "type": "string",
                        "description": "Target chat session ID (when reusing an existing chat session)."
                    },
                    "create_new_workspace": {
                        "type": "boolean",
                        "description": "When true, allocate a fresh workspace in repository_id on each run."
                    },
                    "create_new_session": {
                        "type": "boolean",
                        "description": "When true, start a fresh chat session in workspace_id on each run."
                    },
                    "backend_id": {
                        "type": "string",
                        "description": "Optional agent backend ID to pin on the routine."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional model ID to pin on the routine."
                    }
                },
                "required": ["prompt"]
            }
        }),
        json!({
            "name": MANAGE_ROUTINE,
            "description": "Pause, resume, trigger immediately (`run_now`), or delete an existing scheduled routine.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "routine_id": {
                        "type": "string",
                        "description": "ID of the scheduled routine or wakeup."
                    },
                    "action": {
                        "type": "string",
                        "enum": ["pause", "resume", "run_now", "delete"],
                        "description": "Operation to perform on the routine."
                    }
                },
                "required": ["routine_id", "action"]
            }
        }),
        json!({
            "name": VALIDATE_WORKFLOW,
            "description": "Validate and simulate a Lua factory workflow policy script (hooks: `select_worker`, `select_review`, `after_review`). Always call this before saving or proposing a workflow.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lua_source": {
                        "type": "string",
                        "description": "Complete Lua source code of the workflow policy."
                    },
                    "scenario": {
                        "type": "object",
                        "description": "Optional simulation scenario inputs (tasks, findings, round counts) to exercise the hooks."
                    }
                },
                "required": ["lua_source"]
            }
        }),
        json!({
            "name": SAVE_RECIPE_TEMPLATE,
            "description": "Save or update a named factory recipe template in Claudette, optionally attaching a validated Lua workflow policy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Template name (overwrites an existing template with the same name)."
                    },
                    "recipe": {
                        "type": "object",
                        "description": "Factory recipe definition containing `roles` and optional `guidance`."
                    },
                    "workflow_lua": {
                        "type": "string",
                        "description": "Optional validated Lua workflow policy script. If it returns `guidance` or `roles`, they must match the recipe's own; guidance the recipe leaves empty is filled in from the script."
                    }
                },
                "required": ["name", "recipe"]
            }
        }),
        json!({
            "name": SAVE_WORKFLOW,
            "description": "Validate and save or update a named multi-step workflow definition (version 1) in Claudette's Workflows catalog.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "definition": {
                        "type": "object",
                        "description": "Workflow definition JSON object with `version: 1`, `id`, `start`, optional `title` (up to 80 characters), `description` (up to 300) and `defaults`, and `steps`. Give the workflow a title and description, and each step a short `title`, so people can read it."
                    },
                    "base_revision": {
                        "type": "string",
                        "description": "Needed to replace one of the user's own workflows (source `app`): the `revision` listed with the version you changed. If the user saved it since, the save is refused: list it again and redo your change on that version. Leave out for a new workflow."
                    }
                },
                "required": ["definition"]
            }
        }),
        json!({
            "name": PROPOSE_FACTORY,
            "description": "Display an inline factory proposal card for the user to review and approve. Nothing starts and nothing is spent until the user explicitly accepts the proposal.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repository_id": {
                        "type": "string",
                        "description": "ID of the target registered repository."
                    },
                    "name": {
                        "type": "string",
                        "description": "Optional short name for the proposed factory."
                    },
                    "goal": {
                        "type": "string",
                        "description": "What the factory should accomplish."
                    },
                    "reason": {
                        "type": "string",
                        "description": "Brief explanation of why this work benefits from a factory."
                    },
                    "max_workers": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional suggested maximum number of concurrent workers."
                    },
                    "tasks": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 50,
                        "description": "Ordered list of 1 to 50 draft tasks.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "spec": { "type": "string" },
                                "acceptance": {
                                    "type": "array",
                                    "items": { "type": "string" }
                                },
                                "risk": {
                                    "type": "string",
                                    "enum": ["routine", "risky"]
                                },
                                "depends_on": {
                                    "type": "array",
                                    "items": { "type": "integer", "minimum": 0 }
                                },
                                "hot_files": {
                                    "type": "array",
                                    "items": { "type": "string" }
                                }
                            },
                            "required": ["title"]
                        }
                    },
                    "recipe_template": {
                        "type": "string",
                        "description": "Optional name of a recipe template to preselect."
                    },
                    "workflow_lua": {
                        "type": "string",
                        "description": "Optional validated Lua workflow policy script."
                    }
                },
                "required": ["repository_id", "goal", "reason", "tasks"]
            }
        }),
        json!({
            "name": UPDATE_SETTING,
            "description": "Update one user-configurable Claudette setting from the curated settings registry. Use `claudette_list_settings` first to inspect valid keys and allowed values.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": {
                        "type": "string",
                        "description": "Exact `app_settings` key from `claudette_list_settings`."
                    },
                    "value": {
                        "type": "string",
                        "description": "New value encoded as a string (e.g. `\"true\"`, `\"dark\"`, `\"14\"`)."
                    }
                },
                "required": ["key", "value"]
            }
        }),
    ]
}

// ---------------------------------------------------------------------------
// Typed argument structs & validation helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ListWorkspacesArgs {
    pub repository_id: Option<String>,
    pub include_archived: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ListRoutinesArgs {
    pub repository_id: Option<String>,
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ListFactoriesArgs {
    pub repository_id: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ListSettingsArgs {
    pub category: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateWorkspaceArgs {
    pub repository_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub initial_prompt: Option<String>,
}

impl CreateWorkspaceArgs {
    pub fn validate(&self) -> Result<(), String> {
        if self.repository_id.trim().is_empty() {
            return Err("repository_id must not be empty".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SendPromptArgs {
    pub workspace_id: String,
    pub prompt: String,
    #[serde(default)]
    pub chat_session_id: Option<String>,
    #[serde(default)]
    pub new_session: bool,
    #[serde(default)]
    pub backend_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

impl SendPromptArgs {
    pub fn validate(&self) -> Result<(), String> {
        if self.workspace_id.trim().is_empty() {
            return Err("workspace_id must not be empty".to_string());
        }
        if self.prompt.trim().is_empty() {
            return Err("prompt must not be empty".to_string());
        }
        if self.new_session && self.chat_session_id.is_some() {
            return Err("cannot specify both new_session=true and chat_session_id".to_string());
        }
        Ok(())
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateRoutineArgs {
    #[serde(default)]
    pub name: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub cron_expr: Option<String>,
    #[serde(default)]
    pub fire_at: Option<String>,
    #[serde(default = "default_true")]
    pub recurring: bool,
    #[serde(default)]
    pub repository_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub chat_session_id: Option<String>,
    #[serde(default)]
    pub create_new_workspace: bool,
    #[serde(default)]
    pub create_new_session: bool,
    #[serde(default)]
    pub backend_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

impl CreateRoutineArgs {
    pub fn validate(&self) -> Result<(), String> {
        if self.prompt.trim().is_empty() {
            return Err("prompt must not be empty".to_string());
        }
        let has_cron = self
            .cron_expr
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_fire_at = self
            .fire_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        match (has_cron, has_fire_at) {
            (false, false) => {
                return Err("provide either cron_expr or fire_at".to_string());
            }
            (true, true) => {
                return Err("cron_expr and fire_at are mutually exclusive".to_string());
            }
            (true, false) => {
                let expr = self.cron_expr.as_deref().unwrap_or("").trim();
                if crate::scheduling::parse_cron_expression(expr).is_none() {
                    return Err(format!("invalid 5-field cron expression: {expr:?}"));
                }
            }
            (false, true) => {
                let ts = self.fire_at.as_deref().unwrap_or("").trim();
                DateTime::parse_from_rfc3339(ts)
                    .map_err(|e| format!("invalid RFC3339 fire_at timestamp {ts:?}: {e}"))?;
            }
        }
        if self.create_new_workspace {
            if self
                .repository_id
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                return Err(
                    "repository_id is required when create_new_workspace is true".to_string(),
                );
            }
        } else if self.create_new_session {
            if self
                .workspace_id
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                return Err("workspace_id is required when create_new_session is true".to_string());
            }
        } else {
            let has_target = self
                .chat_session_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                || self
                    .workspace_id
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                || self
                    .repository_id
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty());
            if !has_target {
                return Err(
                    "specify at least one target: chat_session_id, workspace_id, or repository_id"
                        .to_string(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineAction {
    Pause,
    Resume,
    RunNow,
    Delete,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ManageRoutineArgs {
    pub routine_id: String,
    pub action: RoutineAction,
}

impl ManageRoutineArgs {
    pub fn validate(&self) -> Result<(), String> {
        if self.routine_id.trim().is_empty() {
            return Err("routine_id must not be empty".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ValidateWorkflowArgs {
    pub lua_source: String,
    #[serde(default)]
    pub scenario: Option<Value>,
}

impl ValidateWorkflowArgs {
    pub fn validate(&self) -> Result<(), String> {
        if self.lua_source.trim().is_empty() {
            return Err("lua_source must not be empty".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveRecipeTemplateArgs {
    pub name: String,
    pub recipe: Recipe,
    #[serde(default)]
    pub workflow_lua: Option<String>,
}

impl SaveRecipeTemplateArgs {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("name must not be empty".to_string());
        }
        if self.recipe.roles.is_empty() {
            return Err("recipe must define at least one role".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProposeFactoryArgs {
    pub repository_id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub goal: String,
    pub reason: String,
    #[serde(default)]
    pub max_workers: Option<i64>,
    pub tasks: Vec<ProposedTask>,
    #[serde(default)]
    pub recipe_template: Option<String>,
    #[serde(default)]
    pub workflow_lua: Option<String>,
}

impl ProposeFactoryArgs {
    pub fn validate(&self) -> Result<(), String> {
        if self.repository_id.trim().is_empty() {
            return Err("repository_id must not be empty".to_string());
        }
        if self.goal.trim().is_empty() {
            return Err("goal must not be empty".to_string());
        }
        if self.reason.trim().is_empty() {
            return Err("reason must not be empty".to_string());
        }
        if let Some(max_workers) = self.max_workers
            && max_workers < 1
        {
            return Err("max_workers must be at least 1".to_string());
        }
        if self.tasks.is_empty() || self.tasks.len() > 50 {
            return Err(format!(
                "tasks must contain between 1 and 50 items, got {}",
                self.tasks.len()
            ));
        }
        for (idx, task) in self.tasks.iter().enumerate() {
            if task.title.trim().is_empty() {
                return Err(format!("task[{idx}].title must not be empty"));
            }
            for &dep in &task.depends_on {
                if dep >= self.tasks.len() {
                    return Err(format!(
                        "task[{idx}].depends_on index {dep} is out of bounds (tasks len {})",
                        self.tasks.len()
                    ));
                }
                if dep == idx {
                    return Err(format!("task[{idx}] cannot depend on itself"));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateSettingArgs {
    pub key: String,
    pub value: String,
}

impl UpdateSettingArgs {
    /// Validate and return the canonical string value to persist.
    pub fn validate(&self) -> Result<String, String> {
        settings_registry::validate_setting_value(&self.key, &self.value)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn tool_definitions_match_all_tool_names() {
        let defs = tool_definitions();
        assert_eq!(defs.len(), ALL_TOOL_NAMES.len());
        let mut seen = HashSet::new();
        for (def, expected) in defs.iter().zip(ALL_TOOL_NAMES.iter()) {
            let name = def["name"].as_str().expect("tool must have name");
            assert_eq!(name, *expected);
            assert!(name.starts_with("claudette_"), "missing prefix: {name}");
            assert!(seen.insert(name), "duplicate tool name: {name}");
            assert!(
                def["description"]
                    .as_str()
                    .is_some_and(|d| !d.trim().is_empty()),
                "{name} missing description"
            );
            assert_eq!(def["inputSchema"]["type"], "object", "{name} schema");
            assert!(is_app_chat_tool(name));
        }
        assert!(!is_app_chat_tool("send_to_user"));
        assert!(!is_app_chat_tool("propose_factory"));
        assert!(!is_app_chat_tool("ask_user"));
    }

    #[test]
    fn create_routine_args_validation() {
        let valid_cron: CreateRoutineArgs = serde_json::from_value(json!({
            "name": "Nightly",
            "prompt": "Run checks",
            "cron_expr": "0 9 * * 1-5",
            "repository_id": "r1",
            "create_new_workspace": true
        }))
        .unwrap();
        assert!(valid_cron.recurring);
        assert!(valid_cron.validate().is_ok());

        let valid_wakeup: CreateRoutineArgs = serde_json::from_value(json!({
            "prompt": "Follow up",
            "fire_at": "2026-12-30T10:00:00Z",
            "workspace_id": "w1",
            "create_new_session": true
        }))
        .unwrap();
        assert!(valid_wakeup.validate().is_ok());

        // Missing schedule
        let missing: CreateRoutineArgs = serde_json::from_value(json!({
            "prompt": "Run",
            "workspace_id": "w1"
        }))
        .unwrap();
        assert!(missing.validate().is_err());

        // Both cron and fire_at
        let both: CreateRoutineArgs = serde_json::from_value(json!({
            "prompt": "Run",
            "cron_expr": "0 9 * * *",
            "fire_at": "2026-12-30T10:00:00Z",
            "workspace_id": "w1"
        }))
        .unwrap();
        assert!(both.validate().is_err());

        // Bad cron
        let bad_cron: CreateRoutineArgs = serde_json::from_value(json!({
            "prompt": "Run",
            "cron_expr": "not a cron",
            "workspace_id": "w1"
        }))
        .unwrap();
        assert!(bad_cron.validate().is_err());
    }

    #[test]
    fn send_prompt_and_manage_routine_validation() {
        let ok: SendPromptArgs = serde_json::from_value(json!({
            "workspace_id": "w1",
            "prompt": "Explain tests"
        }))
        .unwrap();
        assert!(ok.validate().is_ok());

        let conflict: SendPromptArgs = serde_json::from_value(json!({
            "workspace_id": "w1",
            "prompt": "Hi",
            "new_session": true,
            "chat_session_id": "s1"
        }))
        .unwrap();
        assert!(conflict.validate().is_err());

        let manage: ManageRoutineArgs = serde_json::from_value(json!({
            "routine_id": "rt-1",
            "action": "run_now"
        }))
        .unwrap();
        assert_eq!(manage.action, RoutineAction::RunNow);
        assert!(manage.validate().is_ok());
    }

    #[test]
    fn propose_factory_args_validation() {
        let valid: ProposeFactoryArgs = serde_json::from_value(json!({
            "repository_id": "r1",
            "goal": "Ship feature",
            "reason": "Parallelizable tasks",
            "max_workers": 2,
            "tasks": [
                { "title": "Step 1" },
                { "title": "Step 2", "depends_on": [0] }
            ]
        }))
        .unwrap();
        assert!(valid.validate().is_ok());

        // Self-dependency rejected
        let self_dep: ProposeFactoryArgs = serde_json::from_value(json!({
            "repository_id": "r1",
            "goal": "Ship",
            "reason": "Why",
            "tasks": [{ "title": "Step 1", "depends_on": [0] }]
        }))
        .unwrap();
        assert!(self_dep.validate().is_err());

        // Out-of-bounds dependency rejected
        let oob: ProposeFactoryArgs = serde_json::from_value(json!({
            "repository_id": "r1",
            "goal": "Ship",
            "reason": "Why",
            "tasks": [{ "title": "Step 1", "depends_on": [2] }]
        }))
        .unwrap();
        assert!(oob.validate().is_err());
    }

    #[test]
    fn update_setting_args_delegates_to_registry() {
        let ok: UpdateSettingArgs = serde_json::from_value(json!({
            "key": "theme_mode",
            "value": "DARK"
        }))
        .unwrap();
        assert_eq!(ok.validate().unwrap(), "dark");

        let bad: UpdateSettingArgs = serde_json::from_value(json!({
            "key": "notification_command",
            "value": "rm -rf /"
        }))
        .unwrap();
        assert!(bad.validate().is_err());
    }
}
