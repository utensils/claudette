//! The owner's approval of the commands a workflow runs.
//!
//! A command step runs with everything the owner can do, so a workflow with
//! such steps runs only if the owner wrote them or approved exactly these.
//! An approval belongs to one workflow of one repository, or of the app, and
//! holds a hash of the commands with their steps and `needs_approval`:
//! changing any of those needs a new one, changing a title does not.
//!
//! Not to be confused with a step's `needs_approval`, which makes a run ask
//! at a gate before that step. Commands that do not ask there need this
//! approval most.
//!
//! Only the owner approves and withdraws, in the app: by [`approve`] and
//! [`revoke`], or by typing the
//! commands in the editor (`catalog::owner`). No agent tool, IPC method or
//! paired client may call either; a test checks who does. Approvals are one
//! settings row each, and the generic setters refuse them. Rows of a deleted
//! repository match nothing, because repository ids are never reused.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::catalog::{self, WorkflowCatalogError, WorkflowSource, id_key, settings_error};
use super::format::{Definition, Step};
use crate::db::Database;

/// Every approval's settings key starts with this.
pub const APPROVAL_KEY_PREFIX: &str = "workflow_approval:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Approval {
    fingerprint: String,
}

/// Whether a workflow may run as far as its commands go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// It is built in, or runs no command.
    NotNeeded,
    /// The owner neither wrote nor approved its commands.
    Needed,
    /// The commands changed after the owner approved them.
    Outdated,
    Approved,
}

impl ApprovalStatus {
    pub fn may_run(self) -> bool {
        matches!(self, Self::NotNeeded | Self::Approved)
    }
}

/// One command, as the owner is shown it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepCommand {
    pub step: String,
    pub title: Option<String>,
    /// Program and arguments.
    pub run: Vec<String>,
    /// Whether the run asks before this step.
    pub needs_approval: bool,
}

/// A workflow's commands and whether they may run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandApproval {
    pub status: ApprovalStatus,
    pub commands: Vec<StepCommand>,
    /// Names exactly these commands, to pass back to [`approve`].
    pub fingerprint: String,
}

fn setting_key(source: WorkflowSource, repository_id: Option<&str>, id: &str) -> Option<String> {
    let id = id_key(id);
    match source {
        WorkflowSource::App => Some(format!("{APPROVAL_KEY_PREFIX}app:{id}")),
        WorkflowSource::Repository => {
            repository_id.map(|repo| format!("{APPROVAL_KEY_PREFIX}repository:{repo}:{id}"))
        }
        WorkflowSource::Builtin => None,
    }
}

/// The commands `def` runs, in the order of their steps' names.
pub fn commands(def: &Definition) -> Vec<StepCommand> {
    let of_step = |(name, step): (&String, &Step)| match step {
        Step::Command(step) => Some(StepCommand {
            step: name.clone(),
            title: step.title.clone(),
            run: step.run.clone(),
            needs_approval: step.needs_approval,
        }),
        Step::Agents(_) | Step::Gate(_) | Step::Scm(_) | Step::End(_) => None,
    };
    def.steps.iter().filter_map(of_step).collect()
}

fn fingerprint(commands: &[StepCommand]) -> String {
    let counted: Vec<_> = (commands.iter())
        .map(|c| (&c.step, &c.run, c.needs_approval))
        .collect();
    let json = serde_json::to_vec(&counted).expect("commands serialize");
    format!("{:x}", Sha256::digest(&json))
}

/// The commands of `def`, which is the workflow `def.id` of `source`, and
/// whether they may run. A stored approval that cannot be read counts as none.
pub fn of(
    db: &Database,
    source: WorkflowSource,
    repository_id: Option<&str>,
    def: &Definition,
) -> Result<CommandApproval, WorkflowCatalogError> {
    let commands = commands(def);
    let fingerprint = fingerprint(&commands);
    let status = if source == WorkflowSource::Builtin || commands.is_empty() {
        ApprovalStatus::NotNeeded
    } else {
        stored_status(db, source, repository_id, &def.id, &fingerprint).map_err(settings_error)?
    };
    Ok(CommandApproval {
        status,
        commands,
        fingerprint,
    })
}

fn stored_status(
    db: &Database,
    source: WorkflowSource,
    repository_id: Option<&str>,
    id: &str,
    fingerprint: &str,
) -> rusqlite::Result<ApprovalStatus> {
    let stored = match setting_key(source, repository_id, id) {
        Some(key) => db.get_app_setting(&key)?,
        None => None,
    };
    let stored = stored.and_then(|text| serde_json::from_str::<Approval>(&text).ok());
    Ok(match stored {
        None => ApprovalStatus::Needed,
        Some(approval) if approval.fingerprint == fingerprint => ApprovalStatus::Approved,
        Some(_) => ApprovalStatus::Outdated,
    })
}

/// Whether what [`of`] said of the workflow still lets its commands run.
pub(super) fn stands(
    db: &Database,
    source: WorkflowSource,
    repository_id: Option<&str>,
    id: &str,
    said: &CommandApproval,
) -> rusqlite::Result<bool> {
    if said.status == ApprovalStatus::NotNeeded {
        return Ok(true);
    }
    Ok(stored_status(db, source, repository_id, id, &said.fingerprint)?.may_run())
}

/// The commands to show the owner before they approve them.
pub fn shown(
    db: &Database,
    source: WorkflowSource,
    repository_id: Option<&str>,
    id: &str,
) -> Result<CommandApproval, WorkflowCatalogError> {
    let listed = catalog::get_from(db, repository_id, source, id)?;
    of(db, source, repository_id, usable(&listed)?)
}

fn usable(listed: &catalog::ListedWorkflow) -> Result<&Definition, WorkflowCatalogError> {
    let invalid = || WorkflowCatalogError::Invalid(listed.issues.clone());
    listed.usable().ok_or_else(invalid)
}

/// Approve the workflow's commands as shown to the owner:
/// `shown_fingerprint` is the one [`shown`] gave with them, and a change since
/// then is refused. Returns what was approved.
pub fn approve(
    db: &Database,
    source: WorkflowSource,
    repository_id: Option<&str>,
    id: &str,
    shown_fingerprint: &str,
) -> Result<CommandApproval, WorkflowCatalogError> {
    // So that what it reads is not withdrawn before it writes.
    let tx = db.immediate_tx().map_err(settings_error)?;
    let now = shown(db, source, repository_id, id)?;
    if now.fingerprint != shown_fingerprint {
        return Err(WorkflowCatalogError::CommandsChanged(id.to_string()));
    }
    if now.status.may_run() {
        return Ok(now);
    }
    // What is stored is what was shown, whatever is saved meanwhile.
    store(db, source, repository_id, id, &now.fingerprint)?;
    tx.commit().map_err(settings_error)?;
    Ok(CommandApproval {
        status: ApprovalStatus::Approved,
        ..now
    })
}

/// Withdraw an approval, also of commands the owner typed. Does nothing when
/// there is none. A run that has begun goes on: only a start asks. Without the
/// repository of a repository's workflow nothing could be withdrawn, so that is
/// an error.
pub fn revoke(
    db: &Database,
    source: WorkflowSource,
    repository_id: Option<&str>,
    id: &str,
) -> Result<(), WorkflowCatalogError> {
    match setting_key(source, repository_id, id) {
        Some(key) => db.delete_app_setting(&key).map_err(settings_error),
        None if source == WorkflowSource::Builtin => Ok(()),
        None => Err(WorkflowCatalogError::NotFound(id.to_string())),
    }
}

fn store(
    db: &Database,
    source: WorkflowSource,
    repository_id: Option<&str>,
    id: &str,
    fingerprint: &str,
) -> Result<(), WorkflowCatalogError> {
    let Some(key) = setting_key(source, repository_id, id) else {
        return Ok(());
    };
    let approval = Approval {
        fingerprint: fingerprint.to_string(),
    };
    let json = serde_json::to_string(&approval)
        .map_err(|e| WorkflowCatalogError::Settings(e.to_string()))?;
    db.set_app_setting(&key, &json).map_err(settings_error)
}

/// The owner typed the commands of the app workflow `def`, on top of none but
/// approved ones. In the transaction that saves it.
pub(super) fn typed_in_tx(db: &Database, def: &Definition) -> Result<(), WorkflowCatalogError> {
    let commands = commands(def);
    if commands.is_empty() {
        return Ok(());
    }
    let fingerprint = fingerprint(&commands);
    store(db, WorkflowSource::App, None, &def.id, &fingerprint)
}

/// The app workflow `id` is gone, and its approval with it.
pub(super) fn forget_in_tx(db: &Database, id: &str) -> Result<(), WorkflowCatalogError> {
    revoke(db, WorkflowSource::App, None, id)
}

#[cfg(test)]
mod tests;
