//! Synchronous DB operations behind the Agents settings sections, each on
//! the caller's `Database` so tests run them against a tempdir SQLite.
//! Operations that have a core counterpart call that same core function.

use std::collections::BTreeMap;
use std::path::Path;

use claudette::claude_flags_store as flags;
use claudette::db::Database;
use claudette::model::{
    ClaudeAccount, ClaudeArtifactsMode, PinnedPrompt, PinnedPromptLaunch, Repository,
    RepositoryClaudeAccounts,
};

// ------------------------------------------------------------ pinned prompts

/// Every field the pinned-prompt editor persists (`PromptFields`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptFields {
    pub display_name: String,
    pub prompt: String,
    pub auto_send: bool,
    pub new_session: bool,
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub plan_mode: Option<bool>,
    pub fast_mode: Option<bool>,
    pub thinking_enabled: Option<bool>,
    pub chrome_enabled: Option<bool>,
}

impl PromptFields {
    pub fn of(p: &PinnedPrompt) -> Self {
        Self {
            display_name: p.display_name.clone(),
            prompt: p.prompt.clone(),
            auto_send: p.auto_send,
            new_session: p.new_session,
            model: p.model.clone(),
            model_provider: p.model_provider.clone(),
            plan_mode: p.plan_mode,
            fast_mode: p.fast_mode,
            thinking_enabled: p.thinking_enabled,
            chrome_enabled: p.chrome_enabled,
        }
    }

    fn launch(&self) -> PinnedPromptLaunch {
        PinnedPromptLaunch {
            new_session: self.new_session,
            model: self.model.clone(),
            model_provider: self.model_provider.clone(),
        }
    }
}

/// `list_pinned_prompts_in_scope`.
pub fn list_pinned(db: &Database, repo_id: Option<&str>) -> Result<Vec<PinnedPrompt>, String> {
    db.list_pinned_prompts_in_scope(repo_id)
        .map_err(|e| e.to_string())
}

/// Create a pinned prompt (the name is trimmed).
pub fn create_pinned(
    db: &Database,
    repo_id: Option<&str>,
    f: &PromptFields,
) -> Result<PinnedPrompt, String> {
    db.insert_pinned_prompt(
        repo_id,
        f.display_name.trim(),
        &f.prompt,
        f.auto_send,
        f.plan_mode,
        f.fast_mode,
        f.thinking_enabled,
        f.chrome_enabled,
        &f.launch(),
    )
    .map_err(|e| e.to_string())
}

/// `update_pinned_prompt`.
pub fn update_pinned(db: &Database, id: i64, f: &PromptFields) -> Result<PinnedPrompt, String> {
    db.update_pinned_prompt(
        id,
        f.display_name.trim(),
        &f.prompt,
        f.auto_send,
        f.plan_mode,
        f.fast_mode,
        f.thinking_enabled,
        f.chrome_enabled,
        &f.launch(),
    )
    .map_err(|e| e.to_string())
}

/// `delete_pinned_prompt`.
pub fn delete_pinned(db: &Database, id: i64) -> Result<(), String> {
    db.delete_pinned_prompt(id).map_err(|e| e.to_string())
}

/// `reorder_pinned_prompts`.
pub fn reorder_pinned(db: &Database, repo_id: Option<&str>, ids: &[i64]) -> Result<(), String> {
    db.reorder_pinned_prompts(repo_id, ids)
        .map_err(|e| e.to_string())
}

// -------------------------------------------------------------- CLI flags

/// One stored flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagVal {
    pub enabled: bool,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlagState {
    pub global: BTreeMap<String, FlagVal>,
    pub repo: BTreeMap<String, FlagVal>,
}

fn flag_map(m: std::collections::HashMap<String, flags::FlagValue>) -> BTreeMap<String, FlagVal> {
    m.into_iter()
        .map(|(k, v)| {
            (
                k,
                FlagVal {
                    enabled: v.enabled,
                    value: v.value,
                },
            )
        })
        .collect()
}

pub fn flag_state(db: &Database, repo_id: Option<&str>) -> Result<FlagState, String> {
    let global = flags::load_global(db).map_err(|e| e.to_string())?;
    let repo = match repo_id {
        Some(r) => flags::load_repo_overrides(db, r).map_err(|e| e.to_string())?,
        None => Default::default(),
    };
    Ok(FlagState {
        global: flag_map(global),
        repo: flag_map(repo),
    })
}

/// A new repo override with no value is seeded from the global entry's value.
pub fn set_flag(
    db: &Database,
    repo_id: Option<&str>,
    name: &str,
    enabled: bool,
    value: Option<&str>,
) -> Result<(), String> {
    match repo_id {
        None => flags::set_global_flag(db, name, enabled, value).map_err(|e| e.to_string()),
        Some(repo) => {
            let seeded = match value {
                Some(v) => Some(v.to_string()),
                None => {
                    let existing =
                        flags::load_repo_overrides(db, repo).map_err(|e| e.to_string())?;
                    if existing.contains_key(name) {
                        None
                    } else {
                        flags::load_global(db)
                            .map_err(|e| e.to_string())?
                            .get(name)
                            .and_then(|fv| fv.value.clone())
                    }
                }
            };
            flags::set_repo_override(db, repo, name, enabled, seeded.as_deref())
                .map_err(|e| e.to_string())
        }
    }
}

pub fn clear_flag(db: &Database, repo_id: Option<&str>, name: &str) -> Result<(), String> {
    match repo_id {
        None => flags::clear_global_flag(db, name),
        Some(r) => flags::clear_repo_override(db, r, name),
    }
    .map_err(|e| e.to_string())
}

// -------------------------------------------------------------- documents

pub use claudette::documents::settings::DocumentsSettingsView;

pub fn docs_view(db: &Database) -> DocumentsSettingsView {
    claudette::documents::settings::settings_view(db)
}

#[derive(Debug, Clone)]
pub enum DocsWrite {
    Enabled(bool),
    Cdn(Vec<String>),
    Mode(ClaudeArtifactsMode),
}

pub fn docs_write(db: &Database, w: &DocsWrite) -> Result<(), String> {
    use claudette::documents::settings as d;
    match w {
        DocsWrite::Enabled(on) => d::set_documents_enabled(db, *on).map_err(|e| e.to_string()),
        DocsWrite::Cdn(hosts) => d::set_cdn_allowlist(db, hosts)
            .map(|_| ())
            .map_err(|e| e.to_string()),
        DocsWrite::Mode(m) => d::set_claude_artifacts_mode(db, *m).map_err(|e| e.to_string()),
    }
}

// ------------------------------------------------------------- automation

/// One scheduled task row for the automation settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow {
    pub id: String,
    pub name: Option<String>,
    pub prompt: String,
    pub wakeup: bool,
    pub human_schedule: Option<String>,
    pub cron_expr: Option<String>,
    pub recurring: bool,
    pub enabled: bool,
    pub next_fire_at: Option<String>,
    pub disabled_reason: Option<String>,
    pub last_error: Option<String>,
}

pub fn list_tasks(db: &Database) -> Result<Vec<TaskRow>, String> {
    let rows = db.list_agent_scheduled_tasks().map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|t| TaskRow {
            human_schedule: t
                .cron_expr
                .as_deref()
                .map(claudette::scheduling::cron_to_human),
            id: t.id,
            name: t.name,
            prompt: t.prompt,
            wakeup: t.kind == claudette::scheduling::ScheduledTaskKind::Wakeup,
            cron_expr: t.cron_expr,
            recurring: t.recurring,
            enabled: t.enabled,
            next_fire_at: t.next_fire_at,
            disabled_reason: t.disabled_reason,
            last_error: t.last_error,
        })
        .collect())
}

pub fn delete_task(db: &Database, id: &str) -> Result<(), String> {
    db.delete_agent_scheduled_task(id)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// ------------------------------------------------------- Claude accounts

/// `list_claude_accounts`.
pub fn list_accounts(db: &Database) -> Result<Vec<ClaudeAccount>, String> {
    db.list_claude_accounts().map_err(|e| e.to_string())
}

/// `get_repository_claude_accounts`.
pub fn repo_accounts(db: &Database, repo_id: &str) -> Result<RepositoryClaudeAccounts, String> {
    db.get_repository_claude_accounts(repo_id)
        .map_err(|e| e.to_string())
}

/// `set_repository_claude_accounts`.
pub fn set_repo_accounts(
    db: &Database,
    repo_id: &str,
    a: &RepositoryClaudeAccounts,
) -> Result<RepositoryClaudeAccounts, String> {
    db.set_repository_claude_accounts(repo_id, a)
        .map_err(|e| e.to_string())?;
    repo_accounts(db, repo_id)
}

/// `rename_claude_account`.
pub fn rename_account(db: &Database, id: &str, label: &str) -> Result<(), String> {
    claudette::claude_accounts::rename_account(db, id, label)
}

// ------------------------------------------------------------- repository

/// The editable repository settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoFields {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub setup_script: Option<String>,
    pub archive_script: Option<String>,
    pub custom_instructions: Option<String>,
    pub branch_rename_preferences: Option<String>,
    pub setup_script_auto_run: bool,
    pub archive_script_auto_run: bool,
    pub base_branch: Option<String>,
    pub default_remote: Option<String>,
}

impl RepoFields {
    pub fn of(r: &Repository) -> Self {
        Self {
            id: r.id.clone(),
            name: r.name.clone(),
            icon: r.icon.clone(),
            setup_script: r.setup_script.clone(),
            archive_script: r.archive_script.clone(),
            custom_instructions: r.custom_instructions.clone(),
            branch_rename_preferences: r.branch_rename_preferences.clone(),
            setup_script_auto_run: r.setup_script_auto_run,
            archive_script_auto_run: r.archive_script_auto_run,
            base_branch: r.base_branch.clone(),
            default_remote: r.default_remote.clone(),
        }
    }
}

/// Save the repository settings (blank branch / remote mean auto-detect).
pub fn save_repo(db: &Database, f: &RepoFields) -> Result<Repository, String> {
    let e = |e: rusqlite::Error| e.to_string();
    let base = f.base_branch.as_deref().filter(|s| !s.trim().is_empty());
    let remote = f.default_remote.as_deref().filter(|s| !s.trim().is_empty());
    db.update_repository_name(&f.id, &f.name).map_err(e)?;
    db.update_repository_icon(&f.id, f.icon.as_deref())
        .map_err(e)?;
    db.update_repository_setup_script(&f.id, f.setup_script.as_deref())
        .map_err(e)?;
    db.update_repository_archive_script(&f.id, f.archive_script.as_deref())
        .map_err(e)?;
    db.update_repository_custom_instructions(&f.id, f.custom_instructions.as_deref())
        .map_err(e)?;
    db.update_repository_branch_rename_preferences(&f.id, f.branch_rename_preferences.as_deref())
        .map_err(e)?;
    db.update_repository_setup_script_auto_run(&f.id, f.setup_script_auto_run)
        .map_err(e)?;
    db.update_repository_archive_script_auto_run(&f.id, f.archive_script_auto_run)
        .map_err(e)?;
    db.update_repository_base_branch(&f.id, base).map_err(e)?;
    db.update_repository_default_remote(&f.id, remote)
        .map_err(e)?;
    db.get_repository(&f.id)
        .map_err(e)?
        .ok_or_else(|| "Repository not found".to_string())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoConfigInfo {
    pub has_config_file: bool,
    pub setup_script: Option<String>,
    pub archive_script: Option<String>,
    pub instructions: Option<String>,
    pub parse_error: Option<String>,
}

pub fn repo_config(repo_path: &Path) -> RepoConfigInfo {
    match claudette::config::load_config(repo_path) {
        Ok(Some(cfg)) => RepoConfigInfo {
            has_config_file: true,
            setup_script: cfg.scripts.as_ref().and_then(|s| s.setup.clone()),
            archive_script: cfg.scripts.and_then(|s| s.archive),
            instructions: cfg.instructions,
            parse_error: None,
        },
        Ok(None) => RepoConfigInfo::default(),
        Err(e) => RepoConfigInfo {
            has_config_file: true,
            parse_error: Some(e),
            ..Default::default()
        },
    }
}

pub use claudette::db::RepositoryMcpServer;

pub fn repo_mcps(db: &Database, repo_id: &str) -> Result<Vec<RepositoryMcpServer>, String> {
    db.list_repository_mcp_servers(repo_id)
        .map_err(|e| e.to_string())
}
