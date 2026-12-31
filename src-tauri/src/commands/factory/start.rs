//! Starting a factory, beyond `create_factory` itself: the source chat
//! that comes along into the lead's first brief, starting a draft on its
//! first resume, the setup sheet's per-step checks and its estimate.
//!
//! Policy lives in `claudette::factory::{setup, lead, estimate}`.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};

use claudette::db::Database;
use claudette::factory::estimate::{self, Estimate};
use claudette::factory::lead::{self, DraftStartOutcome};
use claudette::factory::recipe;
use claudette::factory::setup::{self, SetupCheck, SetupIssue};
use claudette::factory::{FactoryError, journal, state};
use claudette::model::{Factory, FactoryStatus, RoleKind, RunStatus};

use super::manage::{
    CmdResult, CommandError, CreateFactoryInput, DEFAULT_MAX_WORKERS, FactoryHost, LEAD_PERMISSION,
    best_effort, lead_vars, open_db, recipe_for_new_factory_in, resume_factory_with,
};
use crate::state::AppState;

/// An agent asked to create or first-start a factory. Agents propose,
/// people start.
pub const AGENT_CANNOT_START: &str = "agent_cannot_start_factory";
pub const AGENT_CANNOT_START_MESSAGE: &str = "only the owner creates or starts a factory; \
     from an agent, call the propose_factory tool to show the owner a proposal instead";

// ----- the source chat -----

/// Record where the factory came from: a `note` event
/// (`data.event = "source_chat"`, `data.chat_session_id`). Best effort.
pub(crate) fn record_source_chat<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    chat_session_id: &str,
) {
    best_effort(factory_id, "record the source chat", || {
        open_db(host.db_path())?
            .insert_factory_event(
                factory_id,
                None,
                None,
                claudette::model::FactoryEventKind::Note,
                "Started from a chat",
                Some(&json!({ "event": "source_chat", "chat_session_id": chat_session_id })),
            )
            .map_err(FactoryError::from)?;
        Ok(())
    });
}

/// `brief` followed by the source chat's section, when there is a source
/// chat with text. A chat that is gone adds nothing.
pub(crate) fn with_source_chat<H: FactoryHost>(
    host: &H,
    brief: String,
    source_chat_session_id: Option<&str>,
) -> String {
    let section = source_chat_session_id.and_then(|session| {
        Database::open(host.db_path())
            .ok()
            .and_then(|db| setup::source_chat_section(&db, session))
    });
    match section {
        Some(section) => format!("{brief}\n\n{section}"),
        None => brief,
    }
}

// ----- drafts -----

/// Resume a factory, or start it if it is a never-started draft: the first
/// resume claims the start (exactly once, however many resumes race) and
/// sends the lead's first brief instead of a wake. Any later resume is the
/// ordinary one. `from_agent`: an agent may not start a draft
/// ([`AGENT_CANNOT_START`]); resuming a started factory is unchanged.
pub(crate) async fn resume_or_start_factory_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    from_agent: bool,
) -> CmdResult<Factory> {
    let started = {
        let db = open_db(host.db_path())?;
        if lead::never_started(&db, factory_id)? {
            if from_agent {
                return Err(CommandError::new(
                    AGENT_CANNOT_START,
                    AGENT_CANNOT_START_MESSAGE,
                ));
            }
            lead::start_draft(&db, factory_id, &super::started_by::starter()?)?
                == DraftStartOutcome::Started
        } else {
            false
        }
    };
    if !started {
        return resume_factory_with(
            host,
            factory_id,
            &super::started_by::resumed_by(from_agent)?,
        );
    }
    send_first_brief(host, factory_id).await;
    host.factory_updated(factory_id);
    Ok(state::get_factory(&open_db(host.db_path())?, factory_id)?)
}

/// What the first brief of a draft needs, read from the stored factory.
struct FirstBrief {
    factory: Factory,
    session_id: String,
    run_id: String,
    role: recipe::ResolvedRole,
    worktree_path: String,
    branch_name: String,
    base_branch: String,
    default_remote: Option<String>,
    repo_path: PathBuf,
    source_chat: Option<String>,
}

fn first_brief(db: &Database, factory: &Factory) -> Result<FirstBrief, String> {
    let session_id = factory
        .lead_session_id
        .clone()
        .ok_or("the factory has no lead session")?;
    let run_id = db
        .list_factory_runs(&factory.id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|r| r.role_kind == RoleKind::Lead && r.status == RunStatus::Running)
        .map(|r| r.id)
        .ok_or("the factory has no running lead run")?;
    let lead_id = factory
        .recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Lead)
        .map(|r| r.id.clone())
        .ok_or("the recipe has no lead role")?;
    let role = recipe::resolve_role(&factory.recipe, &lead_id).map_err(|e| e.to_string())?;
    let ws = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == factory.lead_workspace_id)
        .ok_or("the lead workspace is gone")?;
    let repo = db
        .get_repository(&factory.repository_id)
        .map_err(|e| e.to_string())?
        .ok_or("the repository is gone")?;
    let source_chat = lead::draft_info(db, &factory.id)
        .map_err(|e| e.to_string())?
        .and_then(|d| d.source_chat_session_id);
    Ok(FirstBrief {
        factory: factory.clone(),
        session_id,
        run_id,
        role,
        worktree_path: ws.worktree_path.unwrap_or_default(),
        branch_name: ws.branch_name,
        base_branch: repo.base_branch.unwrap_or_default(),
        default_remote: repo.default_remote,
        repo_path: PathBuf::from(repo.path),
        source_chat,
    })
}

/// Send the lead its first brief, unless whoever started the factory was
/// removed since and it is paused: then its next resume sends it. When they
/// are removed while the brief is on its way, the lead is stopped.
pub(super) async fn deliver_first_brief<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    session_id: &str,
    text: String,
    agent: &claudette::model::RecipeAgent,
    source_chat: Option<&str>,
) -> Result<(), String> {
    let may_be_sent = open_db(host.db_path())
        .and_then(|db| Ok(lead::first_brief_may_be_sent(&db, factory_id, source_chat)?))
        .map_err(|e| e.to_string())?;
    if !may_be_sent {
        tracing::info!(target: "claudette::factory", factory_id, "the factory was paused before its first brief was sent");
        return Ok(());
    }
    host.send_prompt(session_id, text, agent, LEAD_PERMISSION)
        .await?;
    let removed = open_db(host.db_path()).and_then(|db| {
        Ok(
            state::get_factory(&db, factory_id)?.status == FactoryStatus::Paused
                && claudette::factory::starter::pause_reason(&db, factory_id)?.is_some(),
        )
    });
    if matches!(removed, Ok(true))
        && let Err(error) = host.stop_session(session_id).await
    {
        tracing::warn!(target: "claudette::factory", factory_id, %error, "could not stop the lead of a removed person's factory");
    }
    Ok(())
}

/// Send a just-started draft's first brief. Never fails the start: a brief
/// that cannot be built or sent fails the lead run and opens an owner
/// action, as at creation.
async fn send_first_brief<H: FactoryHost>(host: &H, factory_id: &str) {
    let prepared = open_db(host.db_path())
        .map_err(|e| e.to_string())
        .and_then(|db| {
            let factory = state::get_factory(&db, factory_id).map_err(|e| e.to_string())?;
            first_brief(&db, &factory)
        });
    let brief = match prepared {
        Ok(b) => b,
        Err(error) => {
            let run = open_db(host.db_path()).ok().and_then(|db| {
                db.list_factory_runs(factory_id).ok().and_then(|runs| {
                    runs.into_iter()
                        .find(|r| r.role_kind == RoleKind::Lead && r.status == RunStatus::Running)
                })
            });
            match run {
                Some(run) => super::manage::record_failed_brief(host, factory_id, &run.id, &error),
                None => best_effort(factory_id, "record the failed brief", || {
                    let msg = format!("Lead brief could not be sent: {error}");
                    journal::add_owner_action(&open_db(host.db_path())?, factory_id, None, &msg)?;
                    host.notify_owner_action(factory_id, &msg, false);
                    Ok(())
                }),
            }
            return;
        }
    };
    let target_base = if brief.base_branch.trim().is_empty()
        && brief.factory.delivery_mode == claudette::model::DeliveryMode::IntegrationBranch
    {
        claudette::git::default_branch(
            &brief.repo_path.to_string_lossy(),
            brief.default_remote.as_deref(),
        )
        .await
        .unwrap_or_else(|_| "main".to_string())
    } else {
        brief.base_branch.clone()
    };
    let vars = lead_vars(
        &brief.factory,
        &brief.worktree_path,
        &brief.branch_name,
        &target_base,
    );
    let skills = claudette::slash_commands::discover_slash_commands(Some(&brief.repo_path));
    let sent = match recipe::render_prompt(&brief.role, &vars, &skills) {
        Ok(prompt) => {
            let text = with_source_chat(host, prompt.text, brief.source_chat.as_deref());
            let agent = brief.role.agents.first().cloned().unwrap_or_default();
            deliver_first_brief(
                host,
                factory_id,
                &brief.session_id,
                text,
                &agent,
                brief.source_chat.as_deref(),
            )
            .await
        }
        Err(e) => Err(e.to_string()),
    };
    if let Err(error) = sent {
        super::manage::record_failed_brief(host, factory_id, &brief.run_id, &error);
    }
}

// ----- the setup sheet -----

/// Every problem with a setup, for the sheet's steps: the owner's choices
/// ([`setup::setup_issues`]), the recipe (`recipe`), required workspace
/// inputs (`repository_id`) and the proposal (`proposal_id`). The same
/// checks `create_factory` refuses with, so the sheet has no rules of its
/// own. An unknown repository is an error, not an issue.
pub(crate) fn validate_factory_setup_in(
    db: &Database,
    input: &CreateFactoryInput,
) -> CmdResult<Vec<SetupIssue>> {
    let repo = db
        .get_repository(&input.repository_id)
        .map_err(FactoryError::from)?
        .ok_or_else(|| FactoryError::NotFound {
            what: "repository",
            id: input.repository_id.clone(),
        })?;
    let mut issues = Vec::new();
    if repo.required_inputs.as_ref().is_some_and(|f| !f.is_empty()) {
        issues.push(SetupIssue {
            field: "repository_id".into(),
            message: "this repository declares required workspace inputs; factories cannot fill them in yet".into(),
        });
    }
    let defaults = recipe_for_new_factory_in(db, &input.repository_id);
    let max_workers = input
        .max_workers
        .or_else(|| defaults.as_ref().ok().and_then(|d| d.max_workers))
        .unwrap_or(DEFAULT_MAX_WORKERS);
    let delivery_mode = input
        .delivery_mode
        .or_else(|| defaults.as_ref().ok().and_then(|d| d.delivery_mode))
        .unwrap_or_default();
    issues.extend(setup::setup_issues(
        db,
        &SetupCheck {
            repository_id: &input.repository_id,
            name: &input.name,
            max_workers: Some(max_workers),
            budget_usd: input.budget_usd,
            tasks: &input.tasks,
            source_chat_session_id: input.source_chat_session_id.as_deref(),
            delivery_mode: Some(delivery_mode),
            integration_branch: input.integration_branch.as_deref(),
        },
    )?);
    let recipe_issues = match (&input.recipe, &defaults) {
        (Some(r), _) => recipe::validate_recipe(r),
        (None, Ok(d)) => d.issues.clone(),
        (None, Err(e)) => {
            issues.push(SetupIssue {
                field: "recipe".into(),
                message: e.message.clone(),
            });
            Vec::new()
        }
    };
    issues.extend(recipe_issues.iter().map(|i| SetupIssue {
        field: "recipe".into(),
        message: i.to_string(),
    }));
    if let Some(id) = &input.proposal_id
        && let Err(e) = super::proposals::check_acceptable(db, id, &input.repository_id)
    {
        issues.push(SetupIssue {
            field: "proposal_id".into(),
            message: e.message,
        });
    }
    Ok(issues)
}

/// The Plan step's estimate (see `claudette::factory::estimate`); `None`
/// until the repository has enough finished factory tasks.
pub(crate) fn factory_setup_estimate_in(
    db: &Database,
    repository_id: &str,
    task_count: usize,
    risky_count: usize,
    max_workers: i64,
) -> CmdResult<Option<Estimate>> {
    Ok(estimate::factory_setup_estimate(
        db,
        repository_id,
        task_count,
        risky_count,
        max_workers,
    )?)
}

#[tauri::command]
pub async fn validate_factory_setup(
    input: CreateFactoryInput,
    state: State<'_, AppState>,
) -> CmdResult<Vec<SetupIssue>> {
    validate_factory_setup_in(&open_db(&state.db_path)?, &input)
}

#[tauri::command]
pub async fn factory_setup_estimate(
    repository_id: String,
    task_count: usize,
    risky_count: usize,
    max_workers: i64,
    state: State<'_, AppState>,
) -> CmdResult<Option<Estimate>> {
    factory_setup_estimate_in(
        &open_db(&state.db_path)?,
        &repository_id,
        task_count,
        risky_count,
        max_workers,
    )
}

// ----- IPC -----

/// IPC methods of starting a factory, besides `factory_*`'s own.
pub(crate) const IPC_METHODS: &[&str] = &["factory_validate_setup", "factory_setup_estimate"];

#[derive(Deserialize)]
struct EstimateParams {
    repository_id: String,
    task_count: usize,
    #[serde(default)]
    risky_count: usize,
    max_workers: i64,
}

fn ipc_here(db_path: &Path, method: &str, p: &Value) -> Option<CmdResult<Value>> {
    match method {
        "factory_validate_setup" => Some((|| {
            let input: CreateFactoryInput = serde_json::from_value(p.clone())
                .map_err(|e| FactoryError::Invalid(format!("invalid params: {e}")))?;
            Ok(json!(validate_factory_setup_in(
                &open_db(db_path)?,
                &input
            )?))
        })()),
        "factory_setup_estimate" => Some((|| {
            let e: EstimateParams = serde_json::from_value(p.clone())
                .map_err(|e| FactoryError::Invalid(format!("invalid params: {e}")))?;
            Ok(json!(factory_setup_estimate_in(
                &open_db(db_path)?,
                &e.repository_id,
                e.task_count,
                e.risky_count,
                e.max_workers,
            )?))
        })()),
        _ => None,
    }
}

/// Every IPC method of this module and of `proposals`, for `capabilities`.
pub(crate) fn ipc_methods() -> impl Iterator<Item = &'static &'static str> {
    IPC_METHODS.iter().chain(super::proposals::IPC_METHODS)
}

/// Run a start or proposal IPC method against `db_path`. `None` for any
/// other method.
pub(crate) fn ipc_with(
    db_path: &Path,
    method: &str,
    params: &Value,
    on_dismissed: &dyn Fn(&claudette::model::factory_proposal::FactoryProposal),
) -> Option<CmdResult<Value>> {
    ipc_here(db_path, method, params)
        .or_else(|| super::proposals::ipc(db_path, method, params, on_dismissed))
}

/// The app's entry point for [`ipc_methods`], from `factory::ipc::dispatch`.
pub(crate) fn dispatch(
    app: &AppHandle,
    db_path: &Path,
    method: &str,
    params: &Value,
) -> Option<CmdResult<Value>> {
    let emit = |p: &claudette::model::factory_proposal::FactoryProposal| {
        let _ = app.emit(super::proposals::FACTORY_PROPOSAL_UPDATED_EVENT, p);
    };
    ipc_with(db_path, method, params, &emit)
}

#[cfg(test)]
#[path = "start/tests.rs"]
mod tests;
