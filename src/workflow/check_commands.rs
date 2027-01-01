//! The commands the owner may replace when they start a workflow: those of the
//! steps that do not ask first, such as the tests of a repository.
//!
//! A replacement counts for that run only. The last one is remembered for the
//! repository, the workflow and the step, to offer it again. It is offered
//! and never used by itself: only what the owner sends with a start runs.

use std::collections::BTreeMap;

use serde::Serialize;

use super::catalog::{WorkflowSource, id_key};
use super::format::{Definition, Step};
use crate::db::Database;

/// Every remembered command's settings key starts with this.
pub const COMMAND_KEY_PREFIX: &str = "workflow_command:";

/// Program and arguments, by step.
pub type Replacements = BTreeMap<String, Vec<String>>;

/// A command the owner may replace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckCommand {
    pub step: String,
    pub title: Option<String>,
    /// The workflow's own.
    pub run: Vec<String>,
    /// The owner's last replacement in this repository.
    pub remembered: Option<Vec<String>>,
}

/// Why a replacement cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadReplacement {
    /// No such command step, or one the run asks before.
    NotReplaceable,
    /// Without a program.
    Empty,
}

fn setting_key(repository_id: &str, source: WorkflowSource, id: &str, step: &str) -> String {
    let source = match source {
        WorkflowSource::App => "app",
        WorkflowSource::Builtin => "builtin",
        WorkflowSource::Repository => "repository",
    };
    // The step comes last, as the only part that may hold a colon.
    let id = id_key(id);
    format!("{COMMAND_KEY_PREFIX}{repository_id}:{source}:{id}:{step}")
}

/// The commands of `def` the owner may replace. One that was remembered and
/// cannot be read is none.
pub fn list(
    db: &Database,
    repository_id: &str,
    source: WorkflowSource,
    def: &Definition,
) -> rusqlite::Result<Vec<CheckCommand>> {
    let mut found = Vec::new();
    for (name, step) in &def.steps {
        let Step::Command(command) = step else {
            continue;
        };
        if command.needs_approval {
            continue;
        }
        let key = setting_key(repository_id, source, &def.id, name);
        let remembered = db.get_app_setting(&key)?;
        found.push(CheckCommand {
            step: name.clone(),
            title: command.title.clone(),
            run: command.run.clone(),
            remembered: remembered.and_then(|text| serde_json::from_str(&text).ok()),
        });
    }
    Ok(found)
}

/// Put the owner's commands into `def`, a run's own copy. Each one that cannot
/// be used is returned and left out.
pub fn replace(def: &mut Definition, with: &Replacements) -> Vec<(String, BadReplacement)> {
    let mut bad = Vec::new();
    for (name, run) in with {
        match def.steps.get_mut(name) {
            Some(Step::Command(step)) if !step.needs_approval => {
                if run.first().is_none_or(|program| program.trim().is_empty()) {
                    bad.push((name.clone(), BadReplacement::Empty));
                } else {
                    step.run.clone_from(run);
                }
            }
            _ => bad.push((name.clone(), BadReplacement::NotReplaceable)),
        }
    }
    bad
}

/// Remember the commands a run was started with.
pub(super) fn remember(
    db: &Database,
    repository_id: &str,
    source: WorkflowSource,
    id: &str,
    used: &Replacements,
) -> rusqlite::Result<()> {
    for (step, run) in used {
        let json = serde_json::to_string(run)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        db.set_app_setting(&setting_key(repository_id, source, id, step), &json)?;
    }
    Ok(())
}
