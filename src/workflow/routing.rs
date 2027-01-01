//! A step whose agents a plugin chooses: `choose: "lua:<plugin>"`.
//!
//! [`ask`] gives the plugin the workspace's change and gets the names of bots
//! back; [`check`] says whether the step may run them. Neither has a default
//! answer. Every way to have no usable choice is an `Err` with the reason, and
//! the run then asks the owner.
//!
//! The plugin only names bots. [`check`] sends each name through
//! [`bots::check_run`] with the workspace's trust, as for a bot the owner
//! calls, and holds it to the step's own limits. The bot then runs as the run
//! stored it, so a plugin has no way to change what a bot may do.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::executor::access::in_step;
use super::executor::{BotCopy, has_text_of};
use super::format::{Access, AgentsStep, LUA_PREFIX, Report};
use super::store::{Bots, copy_of};
use super::validate::check_roster;
use crate::bots::{self, BotSource, RunnableBot, WorkspaceTrust, effective};
use crate::db::Database;
use crate::model::Workspace;
use crate::model::workflow::WorkflowRun;
use crate::plugin_runtime::PluginRegistry;
use crate::plugin_runtime::decision::{AgentsQuestion, DecisionTask};

pub mod change;
#[cfg(test)]
pub(super) mod tests;

/// The plugin that was asked. Kept with a choice, and with a failure to make
/// one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chooser {
    pub plugin: String,
    /// `None` when the plugin is missing.
    pub version: Option<String>,
}

impl Chooser {
    /// `choose` is a step's, checked by the validator.
    pub fn of(registry: &PluginRegistry, choose: &str) -> Self {
        let plugin = choose.strip_prefix(LUA_PREFIX).unwrap_or(choose).trim();
        let known = registry.plugins.get(plugin);
        Self {
            plugin: plugin.to_string(),
            version: known.map(|p| p.manifest.version.clone()),
        }
    }
}

/// A choice as the run keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(flatten)]
    pub chooser: Chooser,
    pub bots: Vec<String>,
    /// The plugin's own words.
    pub reason: String,
    /// The commit it is about.
    pub commit: Option<String>,
}

/// Where the question comes from.
pub struct Asking<'a> {
    pub worktree: &'a str,
    pub base_branch: &'a str,
    pub workspace: &'a Workspace,
    pub run: &'a WorkflowRun,
    /// The names an answer may hold, from [`names`].
    pub known: BTreeSet<String>,
}

/// Every bot a plugin may name: those the run has a copy of, and those that
/// exist here. [`check`] refuses one that is only in the second group, and
/// can say why.
pub fn names(db: &Database, workspace: &Workspace, bots: &Bots) -> BTreeSet<String> {
    // If the list cannot be read, `check` refuses every bot with the reason.
    let listed = effective::list(db, Some(&workspace.repository_id));
    let listed = listed.map(|list| list.bots).unwrap_or_default();
    let listed = listed.into_iter().map(|bot| bot.entry.handle);
    bots.keys().cloned().chain(listed).collect()
}

/// Ask the plugin which bots to run: their names and its reason.
pub async fn ask(
    registry: &PluginRegistry,
    chooser: &Chooser,
    asking: Asking<'_>,
) -> Result<(Vec<String>, String), String> {
    let files = change::read(asking.worktree, asking.base_branch).await?;
    let question = AgentsQuestion {
        files,
        task: DecisionTask {
            title: asking.workspace.name.clone(),
            description: asking.run.message.clone().unwrap_or_default(),
        },
    };
    let repo = Some(asking.workspace.repository_id.as_str());
    let answer = registry
        .decide_agents(&chooser.plugin, question, &asking.known, repo)
        .await
        .map_err(|e| e.to_string())?;
    Ok((answer.bots, answer.reason))
}

/// Whether `step` may run the bots a plugin chose, or why not.
pub fn check(
    db: &Database,
    workspace: &Workspace,
    step: (&str, &AgentsStep),
    copies: &Bots,
    chosen: &[String],
) -> Result<(), String> {
    check_as(false, db, at(workspace), step, copies, chosen)
}

/// [`check`] for a run of a workflow, where the step's access limits the bot:
/// one that edits files may be chosen to read, and one that only reads not to
/// write. The run's copies decide, and the workspace's trust as it is now.
pub fn check_in_workflow(
    db: &Database,
    workspace: &Workspace,
    step: (&str, &AgentsStep),
    copies: &Bots,
    chosen: &[String],
) -> Result<(), String> {
    check_as(true, db, at(workspace), step, copies, chosen)
}

/// [`check_in_workflow`] for a workspace of the repository that is yet to be
/// made, and trusted. Only to say what a start would meet: what is chosen for a
/// run is checked with its own workspace.
pub(super) fn check_in_new_workspace(
    db: &Database,
    repository_id: &str,
    step: (&str, &AgentsStep),
    copies: &Bots,
    chosen: &[String],
) -> Result<(), String> {
    check_as(true, db, (repository_id, None), step, copies, chosen)
}

/// The repository and the workspace, unless that is yet to be made.
type At<'a> = (&'a str, Option<&'a Workspace>);

fn at(workspace: &Workspace) -> At<'_> {
    (&workspace.repository_id, Some(workspace))
}

/// What was checked just now has to be what runs.
fn unchanged(copy: BotCopy, now: &RunnableBot) -> Result<BotCopy, String> {
    let same = copy.source == now.source()
        && copy.bot.permission <= now.permission()
        && (copy.source != BotSource::Repository
            || (copy.bot == *now.bot() && has_text_of(&copy, now)));
    match same {
        true => Ok(copy),
        false => Err(format!(
            "the bot {:?} changed since the run began",
            copy.bot.handle
        )),
    }
}

fn check_as(
    in_workflow: bool,
    db: &Database,
    (repository_id, workspace): At<'_>,
    (name, step): (&str, &AgentsStep),
    copies: &Bots,
    chosen: &[String],
) -> Result<(), String> {
    // The engine looks at this again. Here it keeps a list it would refuse
    // from being saved as the choice.
    check_roster(name, step, chosen).map_err(|e| e.to_string())?;
    // Read here, so that no caller can claim it.
    let trust = workspace.map_or(WorkspaceTrust::Trusted, |w| {
        bots::trust::of_workspace(db, &w.id)
    });
    for handle in chosen {
        let copy = copy_of(copies, handle);
        let missing = || format!("the run began without the bot {handle:?}");
        let copy = match in_workflow {
            // As a bot the step names: the run has its own, and what became of
            // the one in Settings since changes nothing.
            true => {
                let copy = BotCopy::read(copy.ok_or_else(missing)?)?;
                if copy.source == BotSource::Repository && trust != WorkspaceTrust::Trusted {
                    return Err(format!(
                        "the bot {handle:?} comes from the repository, and this workspace is not \
                         trusted"
                    ));
                }
                copy
            }
            false => {
                let now = bots::check_run(db, repository_id, handle, trust)
                    .map_err(|refusal| refusal.to_string())?;
                unchanged(BotCopy::read(copy.ok_or_else(missing)?)?, &now)?
            }
        };
        let edits = match in_workflow {
            true => in_step(step.access, copy.bot.permission).edits_files(),
            false => copy.edits_files(),
        };
        if in_workflow && step.access == Access::Write && !edits {
            return Err(format!(
                "the bot {handle:?} may not edit files, and this step does"
            ));
        }
        if edits {
            if step.access == Access::Read {
                return Err(format!(
                    "the bot {handle:?} can edit files, and this step only reads"
                ));
            }
            // By the workspace: a run need not come from a chat.
            let reviewed = match workspace {
                Some(w) => db.review_link_row(&w.id).map_err(|e| e.to_string())?,
                None => None,
            };
            if reviewed.is_some() {
                return Err(format!(
                    "the bot {handle:?} edits files, and this workspace is for reviewing a pull \
                     request"
                ));
            }
        }
        // Its report would have an outcome the step does not know.
        let report = step.report();
        if report != Report::Text && report != copy.bot.answer_format.into() {
            return Err(format!(
                "the bot {handle:?} does not answer in the form this step needs"
            ));
        }
    }
    Ok(())
}
