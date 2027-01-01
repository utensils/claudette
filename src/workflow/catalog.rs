//! Workflow catalog: saved app workflows, built-in starter workflows, and
//! repository workflow files (`.claudette/workflows/*.json`), plus read-only
//! discovery of a repository's Lua workflow policy (`.claudette/workflow.lua`
//! or `factory.workflow` / `factory.workflow_lua` in `.claudette.json`).
//!
//! Mirrors `crate::bots`:
//! - App workflows live in `app_settings` under [`APP_WORKFLOWS_SETTING_KEY`],
//!   storing each entry as a raw JSON value so entries written by newer app
//!   versions survive unrelated edits.
//! - Precedence is `app` > `builtin` > `repository` (case-insensitive on `id`).
//! - Generic settings writers must call [`refuse_reserved_setting`] so paired
//!   clients or untrusted callers cannot overwrite saved workflows directly.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

use super::approval::{self, ApprovalStatus};
use super::check_commands;
use super::error::DefinitionError;
use super::format::{
    Access, AgentsStep, Combine, Defaults, Definition, EndStep, FORMAT_VERSION, FailurePolicy,
    GateStep, Outcomes, Report, ScmStep, Step, Wait,
};
use super::validate::Workflow;
use crate::db::Database;
use crate::factory::lua_workflow::LuaWorkflowSummary;
use crate::model::TaskStage;

pub mod owner;
mod save;

pub use save::{Expected, delete, save};

/// App setting holding user-saved app workflow definitions as a JSON array.
pub const APP_WORKFLOWS_SETTING_KEY: &str = "app_workflows";

/// Repo-relative directory scanned for repository workflow JSON files.
pub const REPO_WORKFLOWS_DIR: &str = ".claudette/workflows";

/// Maximum size of a single repository workflow JSON file (512 KiB).
const MAX_REPO_WORKFLOW_BYTES: u64 = 512 * 1024;

/// Maximum length of a workflow identifier.
pub const MAX_WORKFLOW_ID_LEN: usize = 80;

/// Where a workflow definition comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowSource {
    App,
    Builtin,
    Repository,
}

/// One workflow entry in the catalog, usable or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListedWorkflow {
    pub source: WorkflowSource,
    pub id: String,
    pub definition: Option<Definition>,
    pub raw_json: Option<String>,
    pub issues: Vec<DefinitionError>,
    pub shadowed_by: Option<WorkflowSource>,
    pub origin_path: Option<String>,
    /// Names the stored version of an app workflow, to pass back when saving
    /// over it (`save`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Names the version listed here, of any source, to say which one the
    /// owner saw when they start or copy it. Not for saving.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown_revision: Option<String>,
    /// Whether its commands may run. Only for one that can be used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_approval: Option<ApprovalStatus>,
}

impl ListedWorkflow {
    pub fn usable(&self) -> Option<&Definition> {
        if self.issues.is_empty() {
            self.definition.as_ref()
        } else {
            None
        }
    }
}

/// Read-only view of a repository's factory Lua workflow policy, when present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoLuaWorkflowInfo {
    /// Where the policy came from: `".claudette/workflow.lua"`, `"factory.workflow"`,
    /// or `"factory.workflow_lua"`; `".claudette.json"` when that file is broken.
    pub origin: String,
    /// Repo-relative path when loaded from a file.
    pub path: Option<String>,
    /// Empty when it could not be read.
    pub source: String,
    pub summary: Option<LuaWorkflowSummary>,
    /// Why the policy is not in effect.
    pub error: Option<String>,
}

impl RepoLuaWorkflowInfo {
    /// `.claudette.json`, or its `factory` section, cannot be read, so
    /// whatever policy the repository has is not in effect.
    pub(crate) fn unreadable_config(error: &str) -> Self {
        Self {
            origin: ".claudette.json".into(),
            path: Some(".claudette.json".into()),
            source: String::new(),
            summary: None,
            error: Some(error.to_string()),
        }
    }
}

/// All workflows visible for a repository (or app + built-in when no repository
/// is selected).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WorkflowList {
    pub workflows: Vec<ListedWorkflow>,
    pub repository_problem: Option<String>,
    pub repository_lua_workflow: Option<RepoLuaWorkflowInfo>,
}

impl WorkflowList {
    pub fn find(&self, id: &str) -> Option<&ListedWorkflow> {
        let wanted = id_key(id);
        self.workflows
            .iter()
            .find(|w| !wanted.is_empty() && id_key(&w.id) == wanted)
    }
}

/// Why a workflow catalog operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowCatalogError {
    Invalid(Vec<DefinitionError>),
    InvalidId(String),
    IdTaken(String),
    /// Someone saved or deleted the workflow after it was read.
    Changed(String),
    /// The commands are not the ones the owner was shown.
    CommandsChanged(String),
    /// Two workflows of one source have this id, such as two files of a
    /// repository, so the id does not say which is meant.
    IdTwice(String),
    NotFound(String),
    BuiltinReadOnly(String),
    RepositoryNotFound(String),
    Settings(String),
}

impl WorkflowCatalogError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "workflow_invalid",
            Self::InvalidId(_) => "workflow_invalid_id",
            Self::IdTaken(_) => "workflow_id_taken",
            Self::Changed(_) => "workflow_changed",
            Self::CommandsChanged(_) => "commands_changed",
            Self::IdTwice(_) => "workflow_id_twice",
            Self::NotFound(_) | Self::RepositoryNotFound(_) => "not_found",
            Self::BuiltinReadOnly(_) => "workflow_builtin",
            Self::Settings(_) => "config_invalid",
        }
    }
}

impl fmt::Display for WorkflowCatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(issues) => {
                let text: Vec<String> = issues.iter().map(ToString::to_string).collect();
                write!(f, "workflow is invalid: {}", text.join("; "))
            }
            Self::InvalidId(msg) => write!(f, "invalid workflow id: {msg}"),
            Self::IdTaken(id) => write!(f, "a workflow with id {id:?} already exists"),
            Self::Changed(id) => write!(
                f,
                "workflow {id:?} was saved or deleted by someone else since it was read"
            ),
            Self::CommandsChanged(id) => write!(
                f,
                "the commands of workflow {id:?} changed since they were shown; look at them again before approving"
            ),
            Self::IdTwice(id) => write!(
                f,
                "two workflows here have the id {id:?}; give one of them another id"
            ),
            Self::NotFound(id) => write!(f, "no workflow with id {id:?}"),
            Self::BuiltinReadOnly(id) => write!(
                f,
                "{id:?} is a built-in workflow; create a workflow with the same id to replace it"
            ),
            Self::RepositoryNotFound(id) => write!(f, "no repository {id:?}"),
            Self::Settings(msg) => write!(f, "workflows: {msg}"),
        }
    }
}

impl std::error::Error for WorkflowCatalogError {}

/// Refuse a generic settings write to a key that holds app workflows, the
/// owner's approval of a workflow's commands, or a command to offer them. The generic setters (the
/// webview's and a paired client's) take any key, so without this one could
/// approve commands nobody saw.
pub fn refuse_reserved_setting(key: &str) -> Result<(), String> {
    let reserved = [
        approval::APPROVAL_KEY_PREFIX,
        check_commands::COMMAND_KEY_PREFIX,
    ];
    if key == APP_WORKFLOWS_SETTING_KEY || reserved.iter().any(|p| key.starts_with(p)) {
        return Err(format!(
            "The setting {key:?} can only be changed through the workflow commands"
        ));
    }
    Ok(())
}

/// Case-insensitive key used to compare workflow ids.
pub fn id_key(id: &str) -> String {
    id.trim().to_ascii_lowercase()
}

/// Validate a workflow identifier.
pub fn validate_id(id: &str) -> Result<(), String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err("workflow id cannot be empty".into());
    }
    if trimmed != id {
        return Err("workflow id cannot have leading or trailing whitespace".into());
    }
    if id.len() > MAX_WORKFLOW_ID_LEN {
        return Err(format!(
            "workflow id must be at most {MAX_WORKFLOW_ID_LEN} characters"
        ));
    }
    let mut chars = id.chars();
    let first = chars.next().unwrap_or_default();
    if !first.is_ascii_alphanumeric() {
        return Err("workflow id must start with an ASCII letter or digit".into());
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err(
            "workflow id may contain only ASCII letters, digits, hyphens, underscores, and dots"
                .into(),
        );
    }
    Ok(())
}

/// Validate both the workflow's identifier and its definition graph.
pub fn validate_definition(def: &Definition) -> Vec<DefinitionError> {
    let mut issues = Vec::new();
    if let Err(message) = validate_id(&def.id) {
        issues.push(DefinitionError::Malformed { message });
    }
    if let Err(errors) = Workflow::new(def.clone()) {
        issues.extend(errors);
    }
    issues
}

/// Built-in starter workflows shipped with Claudette.
pub fn builtin_workflows() -> Vec<Definition> {
    vec![plan_to_pr(), review_and_fix(), quick_review()]
}

fn outcomes<const N: usize>(pairs: [(&str, &str); N]) -> Outcomes {
    pairs
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn plan_to_pr() -> Definition {
    let mut steps = BTreeMap::new();
    steps.insert(
        "plan".into(),
        Step::Agents(AgentsStep {
            title: Some("Plan the change".into()),
            stage: TaskStage::InFlight,
            agents: vec!["planner".into()],
            choose: None,
            access: Access::Read,
            report: Some(Report::Plan),
            wait: Wait::All,
            combine: None,
            session: None,
            max_rounds: None,
            exhausted: None,
            on: outcomes([("ready", "approve_plan")]),
        }),
    );
    steps.insert(
        "approve_plan".into(),
        Step::Gate(GateStep {
            title: Some("Approve the plan".into()),
            stage: TaskStage::InFlight,
            requires: None,
            on: outcomes([("approve", "implement"), ("revise", "plan")]),
        }),
    );
    steps.insert(
        "implement".into(),
        Step::Agents(AgentsStep {
            title: Some("Make the change".into()),
            stage: TaskStage::InFlight,
            agents: vec!["implementer".into()],
            choose: None,
            access: Access::Write,
            report: Some(Report::Worker),
            wait: Wait::All,
            combine: None,
            session: None,
            max_rounds: None,
            exhausted: None,
            on: outcomes([("completed", "checks")]),
        }),
    );
    steps.insert(
        "checks".into(),
        Step::Command(super::format::CommandStep {
            title: Some("Run the checks".into()),
            stage: TaskStage::InFlight,
            run: vec!["make".into(), "check".into()],
            needs_approval: false,
            timeout_minutes: None,
            on: outcomes([("passed", "review"), ("failed", "incorporate")]),
        }),
    );
    steps.insert(
        "review".into(),
        Step::Agents(AgentsStep {
            title: Some("Review the change".into()),
            stage: TaskStage::InReview,
            agents: Vec::new(),
            choose: Some("lua:review-router".into()),
            access: Access::Read,
            report: Some(Report::Findings),
            wait: Wait::All,
            combine: Some(Combine::Findings),
            session: None,
            max_rounds: None,
            exhausted: None,
            on: outcomes([("clean", "approve"), ("blocking", "incorporate")]),
        }),
    );
    steps.insert(
        "incorporate".into(),
        Step::Agents(AgentsStep {
            title: Some("Fix the problems".into()),
            stage: TaskStage::InFlight,
            agents: vec!["implementer".into()],
            choose: None,
            access: Access::Write,
            report: None,
            wait: Wait::All,
            combine: None,
            session: Some("implement".into()),
            max_rounds: Some(3),
            exhausted: Some("ask_rounds".into()),
            on: outcomes([("completed", "checks")]),
        }),
    );
    steps.insert(
        "ask_rounds".into(),
        Step::Gate(GateStep {
            title: Some("Decide how to go on".into()),
            stage: TaskStage::InReview,
            requires: None,
            on: outcomes([
                ("one_more", "incorporate"),
                ("accept", "approve"),
                ("stop", "stopped"),
            ]),
        }),
    );
    steps.insert(
        "approve".into(),
        Step::Gate(GateStep {
            title: Some("Approve the change".into()),
            stage: TaskStage::AwaitingApproval,
            requires: None,
            on: outcomes([("approve", "open_pr"), ("request_changes", "incorporate")]),
        }),
    );
    steps.insert(
        "open_pr".into(),
        Step::Scm(ScmStep {
            title: Some("Open a pull request".into()),
            stage: TaskStage::AwaitingApproval,
            action: "create_pull_request".into(),
            needs_approval: true,
            on: outcomes([("created", "done")]),
        }),
    );
    steps.insert(
        "done".into(),
        Step::End(EndStep {
            title: Some("Done".into()),
            stage: TaskStage::Done,
        }),
    );
    steps.insert(
        "stopped".into(),
        Step::End(EndStep {
            title: Some("Stopped".into()),
            stage: TaskStage::Backlog,
        }),
    );
    Definition {
        version: FORMAT_VERSION,
        id: "plan-to-pr".into(),
        title: Some("Plan to PR".into()),
        description: Some(
            "Plans a change for you to approve, makes it, then checks and reviews it, and opens a pull request once you approve the result."
                .into(),
        ),
        start: "plan".into(),
        defaults: Defaults {
            failed: FailurePolicy::default(),
        },
        steps,
    }
}

fn review_and_fix() -> Definition {
    let mut steps = BTreeMap::new();
    steps.insert(
        "review".into(),
        Step::Agents(AgentsStep {
            title: Some("Review the change".into()),
            stage: TaskStage::InReview,
            agents: vec!["reviewer".into()],
            choose: None,
            access: Access::Read,
            report: Some(Report::Findings),
            wait: Wait::All,
            combine: Some(Combine::Findings),
            session: None,
            max_rounds: None,
            exhausted: None,
            on: outcomes([("clean", "approve"), ("blocking", "fix")]),
        }),
    );
    steps.insert(
        "fix".into(),
        Step::Agents(AgentsStep {
            title: Some("Fix the findings".into()),
            stage: TaskStage::InFlight,
            agents: vec!["implementer".into()],
            choose: None,
            access: Access::Write,
            report: Some(Report::Worker),
            wait: Wait::All,
            combine: None,
            session: None,
            max_rounds: Some(2),
            exhausted: Some("ask_rounds".into()),
            on: outcomes([("completed", "review")]),
        }),
    );
    steps.insert(
        "ask_rounds".into(),
        Step::Gate(GateStep {
            title: Some("Decide how to go on".into()),
            stage: TaskStage::InReview,
            requires: None,
            on: outcomes([
                ("one_more", "fix"),
                ("accept", "approve"),
                ("stop", "stopped"),
            ]),
        }),
    );
    steps.insert(
        "approve".into(),
        Step::Gate(GateStep {
            title: Some("Approve the change".into()),
            stage: TaskStage::AwaitingApproval,
            requires: None,
            on: outcomes([("approve", "done"), ("request_changes", "fix")]),
        }),
    );
    steps.insert(
        "done".into(),
        Step::End(EndStep {
            title: Some("Done".into()),
            stage: TaskStage::Done,
        }),
    );
    steps.insert(
        "stopped".into(),
        Step::End(EndStep {
            title: Some("Stopped".into()),
            stage: TaskStage::Backlog,
        }),
    );
    Definition {
        version: FORMAT_VERSION,
        id: "review-and-fix".into(),
        title: Some("Review and fix".into()),
        description: Some(
            "Reviews a change and fixes the problems it finds, until the review is clean or you decide."
                .into(),
        ),
        start: "review".into(),
        defaults: Defaults::default(),
        steps,
    }
}

fn quick_review() -> Definition {
    let mut steps = BTreeMap::new();
    steps.insert(
        "review".into(),
        Step::Agents(AgentsStep {
            title: Some("Review the change".into()),
            stage: TaskStage::InReview,
            agents: vec!["reviewer".into()],
            choose: None,
            access: Access::Read,
            report: Some(Report::Findings),
            wait: Wait::All,
            combine: Some(Combine::Findings),
            session: None,
            max_rounds: None,
            exhausted: None,
            on: outcomes([("clean", "done"), ("blocking", "done")]),
        }),
    );
    steps.insert(
        "done".into(),
        Step::End(EndStep {
            title: Some("Done".into()),
            stage: TaskStage::Done,
        }),
    );
    Definition {
        version: FORMAT_VERSION,
        id: "quick-review".into(),
        title: Some("Quick review".into()),
        description: Some(
            "Reviews a change once and reports what it found. It changes nothing.".into(),
        ),
        start: "review".into(),
        defaults: Defaults::default(),
        steps,
    }
}

pub(super) fn settings_error(e: rusqlite::Error) -> WorkflowCatalogError {
    WorkflowCatalogError::Settings(e.to_string())
}

fn load_raw(db: &Database) -> Result<Vec<Box<RawValue>>, WorkflowCatalogError> {
    match db
        .get_app_setting(APP_WORKFLOWS_SETTING_KEY)
        .map_err(settings_error)?
    {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(&text)
            .map_err(|e| WorkflowCatalogError::Settings(format!("stored value is not valid: {e}"))),
        _ => Ok(Vec::new()),
    }
}

fn save_raw(db: &Database, raws: &[Box<RawValue>]) -> Result<(), WorkflowCatalogError> {
    let json =
        serde_json::to_string(raws).map_err(|e| WorkflowCatalogError::Settings(e.to_string()))?;
    db.set_app_setting(APP_WORKFLOWS_SETTING_KEY, &json)
        .map_err(settings_error)
}

fn change(
    db: &Database,
    f: impl FnOnce(&mut Vec<Box<RawValue>>) -> Result<(), WorkflowCatalogError>,
) -> Result<(), WorkflowCatalogError> {
    let tx = db.immediate_tx().map_err(settings_error)?;
    change_in_tx(db, f)?;
    tx.commit().map_err(settings_error)
}

/// [`change`] inside a transaction the caller took with `immediate_tx`.
fn change_in_tx(
    db: &Database,
    f: impl FnOnce(&mut Vec<Box<RawValue>>) -> Result<(), WorkflowCatalogError>,
) -> Result<(), WorkflowCatalogError> {
    let mut raws = load_raw(db)?;
    f(&mut raws)?;
    save_raw(db, &raws)
}

fn raw_id(raw: &RawValue) -> Option<String> {
    let value: Value = serde_json::from_str(raw.get()).ok()?;
    value
        .get("id")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn position(raws: &[Box<RawValue>], id: &str) -> Option<usize> {
    let wanted = id_key(id);
    raws.iter()
        .position(|raw| raw_id(raw).is_some_and(|existing| id_key(&existing) == wanted))
}

fn missing(id: &str) -> WorkflowCatalogError {
    let wanted = id_key(id);
    if builtin_workflows().iter().any(|w| id_key(&w.id) == wanted) {
        WorkflowCatalogError::BuiltinReadOnly(id.to_string())
    } else {
        WorkflowCatalogError::NotFound(id.to_string())
    }
}

fn checked(def: &Definition) -> Result<Box<RawValue>, WorkflowCatalogError> {
    validate_id(&def.id).map_err(WorkflowCatalogError::InvalidId)?;
    Workflow::new(def.clone()).map_err(WorkflowCatalogError::Invalid)?;
    serde_json::value::to_raw_value(def).map_err(|e| WorkflowCatalogError::Settings(e.to_string()))
}

fn parse_entry(
    source: WorkflowSource,
    raw: &str,
    fallback_id: Option<String>,
    origin_path: Option<String>,
) -> ListedWorkflow {
    let value: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return ListedWorkflow {
                source,
                id: fallback_id.unwrap_or_default(),
                definition: None,
                raw_json: Some(raw.to_string()),
                issues: vec![DefinitionError::Malformed {
                    message: e.to_string(),
                }],
                shadowed_by: None,
                origin_path,
                revision: None,
                shown_revision: None,
                command_approval: None,
            };
        }
    };
    let id_from_value = value
        .get("id")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| fallback_id.unwrap_or_default());
    let pretty = serde_json::to_string_pretty(&value).ok();
    let shown_revision = pretty.as_deref().map(save::digest);

    match Workflow::from_value(value.clone()) {
        Ok(wf) => {
            let def = wf.definition().clone();
            let mut issues = Vec::new();
            if let Err(message) = validate_id(&def.id) {
                issues.push(DefinitionError::Malformed { message });
            }
            ListedWorkflow {
                source,
                id: def.id.clone(),
                definition: Some(def),
                raw_json: pretty,
                issues,
                shadowed_by: None,
                origin_path,
                revision: None,
                shown_revision,
                command_approval: None,
            }
        }
        Err(mut issues) => {
            let definition: Option<Definition> = serde_json::from_value(value).ok();
            if let Some(ref d) = definition
                && let Err(message) = validate_id(&d.id)
            {
                issues.insert(0, DefinitionError::Malformed { message });
            }
            ListedWorkflow {
                source,
                id: definition
                    .as_ref()
                    .map(|d| d.id.clone())
                    .unwrap_or(id_from_value),
                definition,
                raw_json: pretty,
                issues,
                shadowed_by: None,
                origin_path,
                revision: None,
                shown_revision,
                command_approval: None,
            }
        }
    }
}

fn load_repo_workflows(repo_path: &Path) -> (Vec<ListedWorkflow>, Option<String>) {
    let dir = repo_path.join(REPO_WORKFLOWS_DIR);
    if !dir.exists() {
        return (Vec::new(), None);
    }
    let canonical_root = match fs::canonicalize(repo_path) {
        Ok(p) => p,
        Err(e) => return (Vec::new(), Some(format!("could not read repository: {e}"))),
    };
    let canonical_dir = match fs::canonicalize(&dir) {
        Ok(p) if p.starts_with(&canonical_root) => p,
        Ok(_) => {
            return (
                Vec::new(),
                Some(format!("{REPO_WORKFLOWS_DIR} escapes repository root")),
            );
        }
        Err(e) => {
            return (
                Vec::new(),
                Some(format!("could not read {REPO_WORKFLOWS_DIR}: {e}")),
            );
        }
    };

    let entries = match fs::read_dir(&canonical_dir) {
        Ok(e) => e,
        Err(e) => {
            return (
                Vec::new(),
                Some(format!("could not list {REPO_WORKFLOWS_DIR}: {e}")),
            );
        }
    };

    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let rel = format!("{REPO_WORKFLOWS_DIR}/{file_name}");
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();

        let canonical = match fs::canonicalize(&path) {
            Ok(p) if p.starts_with(&canonical_root) => p,
            Ok(_) => {
                out.push(ListedWorkflow {
                    source: WorkflowSource::Repository,
                    id: stem,
                    definition: None,
                    raw_json: None,
                    issues: vec![DefinitionError::Malformed {
                        message: "workflow file symlink escapes repository root".into(),
                    }],
                    shadowed_by: None,
                    origin_path: Some(rel),
                    revision: None,
                    shown_revision: None,
                    command_approval: None,
                });
                continue;
            }
            Err(e) => {
                out.push(ListedWorkflow {
                    source: WorkflowSource::Repository,
                    id: stem,
                    definition: None,
                    raw_json: None,
                    issues: vec![DefinitionError::Malformed {
                        message: e.to_string(),
                    }],
                    shadowed_by: None,
                    origin_path: Some(rel),
                    revision: None,
                    shown_revision: None,
                    command_approval: None,
                });
                continue;
            }
        };

        let meta = match fs::metadata(&canonical) {
            Ok(m) if m.is_file() => m,
            _ => continue,
        };
        if meta.len() > MAX_REPO_WORKFLOW_BYTES {
            out.push(ListedWorkflow {
                source: WorkflowSource::Repository,
                id: stem,
                definition: None,
                raw_json: None,
                issues: vec![DefinitionError::Malformed {
                    message: format!("workflow file exceeds {MAX_REPO_WORKFLOW_BYTES} bytes"),
                }],
                shadowed_by: None,
                origin_path: Some(rel),
                revision: None,
                shown_revision: None,
                command_approval: None,
            });
            continue;
        }
        match fs::read_to_string(&canonical) {
            Ok(raw) => out.push(parse_entry(
                WorkflowSource::Repository,
                &raw,
                Some(stem),
                Some(rel),
            )),
            Err(e) => out.push(ListedWorkflow {
                source: WorkflowSource::Repository,
                id: stem,
                definition: None,
                raw_json: None,
                issues: vec![DefinitionError::Malformed {
                    message: e.to_string(),
                }],
                shadowed_by: None,
                origin_path: Some(rel),
                revision: None,
                shown_revision: None,
                command_approval: None,
            }),
        }
    }

    (out, None)
}

/// The id (empty if it has none) and title of each workflow file in the
/// repository at `repo_path`, usable or not, and why its folder could not be
/// read.
pub(crate) fn repository_workflow_names(
    repo_path: &Path,
) -> (Vec<(String, Option<String>)>, Option<String>) {
    let (workflows, problem) = load_repo_workflows(repo_path);
    let names = workflows
        .into_iter()
        .map(|w| (w.id, w.definition.and_then(|d| d.title)));
    (names.collect(), problem)
}

/// The factory Lua workflow policy the repository chose (`.claudette/workflow.lua`
/// or `factory.workflow` / `factory.workflow_lua` in `.claudette.json`), as
/// `config::load_config` resolved it for new factories. One that is broken,
/// and so not in effect, has an error.
pub fn inspect_repo_lua_workflow(repo_path: &Path) -> Option<RepoLuaWorkflowInfo> {
    match crate::config::load_config(repo_path) {
        Ok(config) => config?.workflow_policy,
        Err(err) => Some(RepoLuaWorkflowInfo::unreadable_config(&err)),
    }
}

/// List all app, built-in, and (optionally) repository workflows.
pub fn list(
    db: &Database,
    repository_id: Option<&str>,
) -> Result<WorkflowList, WorkflowCatalogError> {
    let app_entries: Vec<ListedWorkflow> = load_raw(db)?
        .iter()
        .map(|raw| ListedWorkflow {
            revision: Some(save::revision(raw)),
            ..parse_entry(WorkflowSource::App, raw.get(), None, None)
        })
        .collect();

    let builtin_entries: Vec<ListedWorkflow> = builtin_workflows()
        .into_iter()
        .map(|def| {
            let raw_json = serde_json::to_string_pretty(&def).ok();
            let shown_revision = raw_json.as_deref().map(save::digest);
            ListedWorkflow {
                source: WorkflowSource::Builtin,
                id: def.id.clone(),
                definition: Some(def),
                raw_json,
                issues: Vec::new(),
                shadowed_by: None,
                origin_path: None,
                revision: None,
                shown_revision,
                command_approval: None,
            }
        })
        .collect();

    let (repo_entries, repository_problem, repository_lua_workflow) = match repository_id {
        Some(id) => {
            let repo = db
                .get_repository(id)
                .map_err(settings_error)?
                .ok_or_else(|| WorkflowCatalogError::RepositoryNotFound(id.to_string()))?;
            let path = Path::new(&repo.path);
            let (entries, problem) = load_repo_workflows(path);
            let lua_info = inspect_repo_lua_workflow(path);
            (entries, problem, lua_info)
        }
        None => (Vec::new(), None, None),
    };

    let mut holders: HashMap<String, WorkflowSource> = HashMap::new();
    let mut workflows = Vec::new();
    for mut entry in app_entries
        .into_iter()
        .chain(builtin_entries)
        .chain(repo_entries)
    {
        if !entry.id.is_empty() {
            let key = id_key(&entry.id);
            let holder = *holders.entry(key).or_insert(entry.source);
            if holder != entry.source {
                entry.shadowed_by = Some(holder);
            }
        }
        if let Some(def) = entry.usable() {
            let approval = approval::of(db, entry.source, repository_id, def)?;
            entry.command_approval = Some(approval.status);
        }
        workflows.push(entry);
    }

    Ok(WorkflowList {
        workflows,
        repository_problem,
        repository_lua_workflow,
    })
}

/// Look up the effective workflow with `id`.
pub fn get(
    db: &Database,
    repository_id: Option<&str>,
    id: &str,
) -> Result<ListedWorkflow, WorkflowCatalogError> {
    list(db, repository_id)?
        .find(id)
        .cloned()
        .ok_or_else(|| WorkflowCatalogError::NotFound(id.to_string()))
}

/// The workflow `id` of exactly this source, shadowed or not. Refused if two
/// have that id.
pub fn get_from(
    db: &Database,
    repository_id: Option<&str>,
    source: WorkflowSource,
    id: &str,
) -> Result<ListedWorkflow, WorkflowCatalogError> {
    let wanted = id_key(id);
    let is_it = |w: &ListedWorkflow| w.source == source && id_key(&w.id) == wanted;
    let mut found = list(db, repository_id)?.workflows.into_iter().filter(is_it);
    let not_found = || WorkflowCatalogError::NotFound(id.to_string());
    let workflow = found.next().ok_or_else(not_found)?;
    match found.next() {
        Some(_) => Err(WorkflowCatalogError::IdTwice(id.to_string())),
        None => Ok(workflow),
    }
}

/// Create a new app workflow definition. Its commands are not approved; what
/// the owner types is saved with [`owner::create_typed`].
pub fn create(db: &Database, def: Definition) -> Result<Definition, WorkflowCatalogError> {
    let raw = checked(&def)?;
    change(db, |raws| push_new(raws, raw, &def.id))?;
    Ok(def)
}

fn push_new(
    raws: &mut Vec<Box<RawValue>>,
    raw: Box<RawValue>,
    id: &str,
) -> Result<(), WorkflowCatalogError> {
    if position(raws, id).is_some() {
        return Err(WorkflowCatalogError::IdTaken(id.to_string()));
    }
    raws.push(raw);
    Ok(())
}

/// Save `def`, over an app workflow with its id if there is one, for a caller
/// that saves more in the same `immediate_tx`, which it must hold.
pub(crate) fn put_in_tx(db: &Database, def: &Definition) -> Result<(), WorkflowCatalogError> {
    let raw = checked(def)?;
    change_in_tx(db, |raws| {
        match position(raws, &def.id) {
            Some(at) => raws[at] = raw,
            None => raws.push(raw),
        }
        Ok(())
    })
}

#[cfg(test)]
mod repo_policy_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Repository;

    #[test]
    fn all_builtin_workflows_are_valid() {
        let builtins = builtin_workflows();
        assert!(builtins.len() >= 3);
        for def in builtins {
            assert!(
                validate_definition(&def).is_empty(),
                "built-in workflow {} failed validation: {:?}",
                def.id,
                validate_definition(&def)
            );
        }
    }

    #[test]
    fn crud_and_precedence_with_builtins() {
        let db = Database::open_in_memory().unwrap();
        let mut custom = quick_review();
        custom.id = "custom-review".into();

        create(&db, custom.clone()).unwrap();
        assert!(matches!(
            create(&db, custom.clone()),
            Err(WorkflowCatalogError::IdTaken(_))
        ));

        let listed = list(&db, None).unwrap();
        assert_eq!(
            listed.find("custom-review").unwrap().source,
            WorkflowSource::App
        );
        assert_eq!(
            listed.find("plan-to-pr").unwrap().source,
            WorkflowSource::Builtin
        );

        // App workflow with same id shadows built-in.
        let mut override_builtin = quick_review();
        override_builtin.id = "plan-to-pr".into();
        create(&db, override_builtin).unwrap();
        let listed = list(&db, None).unwrap();
        let entries: Vec<_> = listed
            .workflows
            .iter()
            .filter(|w| w.id == "plan-to-pr")
            .collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].source, WorkflowSource::App);
        assert_eq!(entries[0].shadowed_by, None);
        assert_eq!(entries[1].source, WorkflowSource::Builtin);
        assert_eq!(entries[1].shadowed_by, Some(WorkflowSource::App));

        // Rename custom workflow.
        let mut renamed = custom.clone();
        renamed.id = "custom-review-v2".into();
        save(&db, "custom-review", Expected::Anything, &renamed).unwrap();
        assert!(get(&db, None, "custom-review").is_err());
        assert!(get(&db, None, "custom-review-v2").is_ok());

        // Delete app override restores built-in; deleting built-in fails.
        delete(&db, "plan-to-pr", Expected::Anything).unwrap();
        assert!(matches!(
            delete(&db, "plan-to-pr", Expected::Anything),
            Err(WorkflowCatalogError::BuiltinReadOnly(_))
        ));
    }

    #[test]
    fn loads_repo_workflows_and_lua_policy() {
        let dir = tempfile::tempdir().unwrap();
        let wf_dir = dir.path().join(REPO_WORKFLOWS_DIR);
        fs::create_dir_all(&wf_dir).unwrap();

        let mut repo_wf = quick_review();
        repo_wf.id = "repo-lint-review".into();
        fs::write(
            wf_dir.join("repo-lint-review.json"),
            serde_json::to_string_pretty(&repo_wf).unwrap(),
        )
        .unwrap();
        fs::write(wf_dir.join("broken.json"), "{ not json").unwrap();
        fs::write(
            dir.path().join(".claudette/workflow.lua"),
            "return { guidance = 'Check migrations carefully' }",
        )
        .unwrap();

        let db = Database::open_in_memory().unwrap();
        let repo = Repository {
            id: "repo-demo".into(),
            path: dir.path().to_string_lossy().into(),
            name: "demo".into(),
            path_slug: "demo".into(),
            icon: None,
            created_at: "2026-12-29T00:00:00Z".into(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();

        let listed = list(&db, Some(&repo.id)).unwrap();
        let good = listed.find("repo-lint-review").unwrap();
        assert_eq!(good.source, WorkflowSource::Repository);
        assert!(good.issues.is_empty());

        let broken = listed
            .workflows
            .iter()
            .find(|w| w.source == WorkflowSource::Repository && w.id == "broken")
            .unwrap();
        assert!(!broken.issues.is_empty());

        let lua = listed.repository_lua_workflow.expect("repo lua workflow");
        assert_eq!(lua.origin, ".claudette/workflow.lua");
        assert!(lua.error.is_none());
        assert!(lua.summary.is_some());
    }

    #[test]
    fn refuses_reserved_setting_key() {
        assert!(refuse_reserved_setting(APP_WORKFLOWS_SETTING_KEY).is_err());
        assert!(refuse_reserved_setting("theme").is_ok());
    }

    #[test]
    fn built_ins_have_a_title_and_description_and_each_step_a_title() {
        for def in builtin_workflows() {
            assert!(
                def.title.is_some() && def.description.is_some(),
                "{}",
                def.id
            );
            for (name, step) in &def.steps {
                assert!(step.title().is_some(), "{} {name}", def.id);
            }
        }
    }

    /// Each bot a built-in workflow names comes with the app and may do what
    /// its step needs.
    #[test]
    fn built_ins_name_only_bots_the_app_has() {
        let db = Database::open_in_memory().unwrap();
        let bots = crate::bots::effective::list(&db, None).unwrap();
        for def in builtin_workflows() {
            for (name, step) in &def.steps {
                let Step::Agents(agents) = step else { continue };
                for handle in &agents.agents {
                    let at = format!("{} {name}: {handle}", def.id);
                    let bot = bots.find(handle).expect(&at);
                    let access = bot.access.expect(&at);
                    assert_eq!(access.edits_files(), step.writes(), "{at}");
                    let format = bot.entry.usable().expect(&at).answer_format;
                    assert_eq!(
                        serde_json::to_value(format).unwrap(),
                        serde_json::to_value(agents.report()).unwrap(),
                        "{at}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_new_fields_survive_create_update_and_list() {
        let db = Database::open_in_memory().unwrap();
        let mut def = plan_to_pr();
        def.id = "mine".into();
        if let Some(Step::Command(checks)) = def.steps.get_mut("checks") {
            checks.timeout_minutes = Some(45);
        }
        create(&db, def.clone()).unwrap();
        assert_eq!(
            get(&db, None, "mine").unwrap().definition,
            Some(def.clone())
        );

        def.title = Some("Changed".into());
        def.description = None;
        save(&db, "mine", Expected::Anything, &def).unwrap();
        let listed = get(&db, None, "mine").unwrap();
        assert_eq!(listed.definition, Some(def.clone()));
        assert!(!listed.raw_json.unwrap().contains("null"));

        def.title = Some("two\nlines".into());
        assert!(matches!(
            save(&db, "mine", Expected::Anything, &def),
            Err(WorkflowCatalogError::Invalid(_))
        ));
    }
}
