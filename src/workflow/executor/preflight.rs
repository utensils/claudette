//! Everything that speaks against starting a workflow, found before anything
//! is written. [`Executor::preflight`] shows it, and
//! [`Executor::start_workflow`] refuses by the same [`Executor::check_workflow`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::super::approval::{self, CommandApproval};
use super::super::catalog::{self, WorkflowCatalogError, WorkflowSource, id_key};
use super::super::check_commands::{self, BadReplacement, CheckCommand, Replacements};
use super::super::format::{AgentsStep, Definition, Step};
use super::super::routing::{self, Chooser};
use super::super::store::{Bots, copy_of};
use super::super::validate::Workflow;
use super::access::read_only_writers;
use super::provider::NoProvider;
use super::start::StartError;
use super::{Done, Executor, Place, pull_request};
use crate::bots::model::handle_key;
use crate::bots::{self, BotRefusal, RunnableBot, WorkspaceTrust, effective};
use crate::db::Database;
use crate::env_provider::ResolvedEnv;
use crate::git::commit::{LIMIT, Worktree};
use crate::git::push::{PushError, check_not_protected};
use crate::git::{default_branch, has_uncommitted_changes, head_commit};
use crate::model::{Repository, SessionStatus};
use crate::plugin_runtime::PluginRegistry;

/// A workflow the owner wants to run.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StartWorkflow {
    pub workspace_id: String,
    /// The chat the run belongs to. Without one nothing starts.
    pub chat_session_id: Option<String>,
    pub chat_message_id: Option<String>,
    pub source: WorkflowSource,
    pub workflow_id: String,
    /// The `shown_revision` of the version the owner saw.
    pub shown_revision: String,
    /// What the run is to do.
    pub request: Option<String>,
    pub quote: Option<String>,
    /// The owner's own commands for steps that do not ask first.
    #[serde(default)]
    pub commands: Replacements,
}

/// What [`Executor::preflight`] looks at.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PreflightWorkflow {
    /// Where it would run. `None` for a workspace that is yet to be made.
    pub workspace_id: Option<String>,
    /// The repository a new workspace would be made in. Does not count beside
    /// a `workspace_id`.
    pub repository_id: Option<String>,
    /// `None` for a chat that is yet to be made.
    pub chat_session_id: Option<String>,
    pub source: WorkflowSource,
    pub workflow_id: String,
    pub shown_revision: String,
    #[serde(default)]
    pub commands: Replacements,
}

impl From<&StartWorkflow> for PreflightWorkflow {
    fn from(start: &StartWorkflow) -> Self {
        Self {
            workspace_id: Some(start.workspace_id.clone()),
            repository_id: None,
            chat_session_id: start.chat_session_id.clone(),
            source: start.source,
            workflow_id: start.workflow_id.clone(),
            shown_revision: start.shown_revision.clone(),
            commands: start.commands.clone(),
        }
    }
}

/// One reason not to start, with the step or bot it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StartProblem {
    /// One of [`code`].
    pub code: &'static str,
    pub message: String,
    pub step: Option<String>,
    /// The bot's handle, as the step spells it.
    pub bot: Option<String>,
    /// The workflow that runs in the workspace already.
    pub run: Option<String>,
}

/// The codes of a [`StartProblem`]. Stable: the UI words each one and offers
/// its fix.
pub mod code {
    pub const WORKSPACE_NOT_FOUND: &str = "workspace_not_found";
    /// Only from a preflight for a new workspace.
    pub const REPOSITORY_NOT_FOUND: &str = "repository_not_found";
    /// It is archived or has no files.
    pub const WORKSPACE_UNAVAILABLE: &str = "workspace_unavailable";
    /// The owner can allow its code in the app.
    pub const WORKSPACE_NOT_TRUSTED: &str = "workspace_not_trusted";
    /// Its trust cannot be read, or the database and the marker at the worktree
    /// disagree. The app has nothing to allow.
    pub const WORKSPACE_TRUST_UNKNOWN: &str = "workspace_trust_unknown";
    /// It was made to review a pull request, and a step writes or runs a command.
    pub const REVIEW_WORKSPACE: &str = "review_workspace";
    /// A step writes, so these would end up in its commit.
    pub const UNCOMMITTED_CHANGES: &str = "uncommitted_changes";
    /// Git could not say whether there are any.
    pub const CHANGES_UNKNOWN: &str = "changes_unknown";
    /// The step needs a commit to ask or choose about, and the branch has none
    /// that can be read.
    pub const NO_COMMIT: &str = "no_commit";
    /// [`StartProblem::run`] says which.
    pub const RUN_ACTIVE: &str = "workflow_run_active";
    pub const CHAT_NOT_FOUND: &str = "chat_not_found";
    pub const CHAT_CLOSED: &str = "chat_closed";
    /// It is a bot's own.
    pub const CHAT_OF_BOT: &str = "chat_of_bot";
    pub const WORKFLOW_NOT_FOUND: &str = "workflow_not_found";
    /// Two files of the repository have its id.
    pub const WORKFLOW_ID_TWICE: &str = "workflow_id_twice";
    pub const WORKFLOW_CHANGED: &str = "workflow_changed";
    pub const WORKFLOW_INVALID: &str = "workflow_invalid";
    pub const COMMANDS_NEED_APPROVAL: &str = "commands_need_approval";
    /// The step has no command the owner may replace at the start.
    pub const COMMAND_NOT_REPLACEABLE: &str = "command_not_replaceable";
    pub const COMMAND_EMPTY: &str = "command_empty";
    /// This version cannot run the step.
    pub const STEP_NOT_SUPPORTED: &str = "step_not_supported";
    pub const BOT_UNKNOWN: &str = "bot_unknown";
    pub const BOT_INVALID: &str = "bot_invalid";
    pub const BOT_NEEDS_APPROVAL: &str = "bot_needs_approval";
    pub const BOT_APPROVAL_OUTDATED: &str = "bot_approval_outdated";
    pub const BOT_APPROVED_GONE: &str = "bot_approved_gone";
    pub const BOTS_UNREADABLE: &str = "bots_unreadable";
    pub const BOT_INSTRUCTIONS: &str = "bot_instructions";
    pub const BOT_AGENT_UNAVAILABLE: &str = "bot_agent_unavailable";
    /// The step writes, and the bot may only read.
    pub const BOT_CANNOT_EDIT: &str = "bot_cannot_edit";
    /// The plugin that chooses the step's bots is missing, off, or for
    /// something else.
    pub const PLUGIN_MISSING: &str = "plugin_missing";
    /// None of the bots here could work at a step whose plugin chooses them.
    pub const NO_BOT_TO_CHOOSE: &str = "no_bot_to_choose";

    /// The repository has no remote to push to.
    pub const NO_REMOTE: &str = "no_remote";
    /// The base branch is on another remote than the branch would go to.
    pub const BASE_ON_OTHER_REMOTE: &str = "base_on_other_remote";
    /// The remote has more than one address to push to.
    pub const SEVERAL_PUSH_URLS: &str = "several_push_urls";
    /// The workspace is on a branch that others build on, such as the base
    /// branch.
    pub const PROTECTED_BRANCH: &str = "protected_branch";
    /// No source control plugin is for the repository's remote, or it is off.
    pub const NO_PROVIDER: &str = "no_provider";
    /// That plugin cannot do what the step needs.
    pub const PROVIDER_CANNOT: &str = "provider_cannot";
    /// The command line tool of that plugin is not installed.
    pub const PROVIDER_TOOL_MISSING: &str = "provider_tool_missing";
    /// That tool says that nobody is signed in.
    pub const PROVIDER_NOT_SIGNED_IN: &str = "provider_not_signed_in";

    pub const ALL: [&str; 40] = [
        WORKSPACE_NOT_FOUND,
        REPOSITORY_NOT_FOUND,
        WORKSPACE_UNAVAILABLE,
        WORKSPACE_NOT_TRUSTED,
        WORKSPACE_TRUST_UNKNOWN,
        REVIEW_WORKSPACE,
        UNCOMMITTED_CHANGES,
        CHANGES_UNKNOWN,
        NO_COMMIT,
        RUN_ACTIVE,
        CHAT_NOT_FOUND,
        CHAT_CLOSED,
        CHAT_OF_BOT,
        WORKFLOW_NOT_FOUND,
        WORKFLOW_ID_TWICE,
        WORKFLOW_CHANGED,
        WORKFLOW_INVALID,
        COMMANDS_NEED_APPROVAL,
        COMMAND_NOT_REPLACEABLE,
        COMMAND_EMPTY,
        STEP_NOT_SUPPORTED,
        BOT_UNKNOWN,
        BOT_INVALID,
        BOT_NEEDS_APPROVAL,
        BOT_APPROVAL_OUTDATED,
        BOT_APPROVED_GONE,
        BOTS_UNREADABLE,
        BOT_INSTRUCTIONS,
        BOT_AGENT_UNAVAILABLE,
        BOT_CANNOT_EDIT,
        PLUGIN_MISSING,
        NO_BOT_TO_CHOOSE,
        NO_REMOTE,
        BASE_ON_OTHER_REMOTE,
        SEVERAL_PUSH_URLS,
        PROTECTED_BRANCH,
        NO_PROVIDER,
        PROVIDER_CANNOT,
        PROVIDER_TOOL_MISSING,
        PROVIDER_NOT_SIGNED_IN,
    ];
}

/// What a start would meet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Preflight {
    /// Empty when the workflow can start now.
    pub problems: Vec<StartProblem>,
    /// The workflow's commands, to show before approving them. `None` when
    /// there is no such workflow, or it is not valid.
    pub approval: Option<CommandApproval>,
    /// The commands the owner may replace at the start.
    pub check_commands: Vec<CheckCommand>,
}

impl Preflight {
    pub(super) fn add(&mut self, code: &'static str, message: impl Into<String>) {
        self.about(code, None, None, message);
    }

    fn about(
        &mut self,
        code: &'static str,
        step: Option<&str>,
        bot: Option<&str>,
        message: impl Into<String>,
    ) {
        self.problems.push(StartProblem {
            code,
            message: message.into(),
            step: step.map(str::to_string),
            bot: bot.map(str::to_string),
            run: None,
        });
    }

    pub(super) fn add_active(&mut self, run: String) {
        self.problems.push(StartProblem {
            code: code::RUN_ACTIVE,
            message: "another workflow is running in this workspace".into(),
            step: None,
            bot: None,
            run: Some(run),
        });
    }
}

/// Where the workflow would run.
struct Target {
    repository_id: String,
    repo_path: String,
    trust: WorkspaceTrust,
    /// `None` for a workspace that is yet to be made.
    place: Option<Place>,
}

/// What a run is made of: its own copies, which later edits do not reach.
pub(super) struct Ready {
    pub place: Place,
    /// With the owner's commands in it.
    pub workflow: Workflow,
    /// Of the commands as the workflow names them.
    pub approval: Option<CommandApproval>,
    pub bots: Bots,
}

/// Whether the workspace's branch may be pushed to the remote, asked without
/// the network: the push asks the remote itself again. For a workspace that is
/// yet to be made only what the repository says counts.
async fn check_branch(
    repo: &Repository,
    place: Option<&Place>,
) -> Result<(), (&'static str, String)> {
    let env = ResolvedEnv::default();
    let worktree = Worktree {
        path: &repo.path,
        env: &env,
        limit: LIMIT,
    };
    let known = default_branch(&repo.path, repo.default_remote.as_deref()).await;
    let base = (repo.base_branch.clone()).or_else(|| known.as_ref().ok().cloned());
    let base = base.unwrap_or_else(|| "main".into());
    let target = worktree
        .push_target(repo.default_remote.as_deref(), &base)
        .await;
    let target = match target {
        Ok(target) => worktree.push_url(&target.remote).await.map(|_| target),
        none => none,
    };
    let checked = target.and_then(|target| {
        let Some(place) = place else { return Ok(()) };
        let prefix = format!("{}/", target.remote);
        let known = known.as_deref().ok();
        let default = known.and_then(|branch| branch.strip_prefix(&prefix));
        let others = [Some(target.base.as_str()), default];
        check_not_protected(&place.workspace.branch_name, others.into_iter().flatten())
    });
    match checked {
        // Any other is for the step to say: the start must not fail for it.
        Err(PushError::Refused {
            code:
                why @ (code::BASE_ON_OTHER_REMOTE
                | code::SEVERAL_PUSH_URLS
                | code::PROTECTED_BRANCH
                | code::NO_REMOTE),
            text,
        }) => Err((why, text)),
        _ => Ok(()),
    }
}

/// Whether this version can carry the step out: the only place that decides
/// it. When a kind of step can run, answer `true` for it here.
fn supported(step: &Step) -> bool {
    match step {
        Step::Agents(_) | Step::Gate(_) | Step::Command(_) | Step::End(_) => true,
        Step::Scm(step) => pull_request::can_do(&step.action),
    }
}

impl Executor {
    /// Every reason a start would be refused now. Writes nothing. For a
    /// workspace that is yet to be made it leaves out what depends on one; the
    /// start then looks at that too.
    pub async fn preflight(&self, asked: &PreflightWorkflow) -> Done<Preflight> {
        Ok(self.check(asked).await?.0)
    }

    /// What speaks against the start, and what the run would be made of as far
    /// as that is known.
    pub(super) async fn check_workflow(
        &self,
        start: &StartWorkflow,
    ) -> Done<(Preflight, Option<Ready>)> {
        self.check(&start.into()).await
    }

    /// Nothing is ready without a workspace and a valid workflow.
    async fn check(&self, asked: &PreflightWorkflow) -> Done<(Preflight, Option<Ready>)> {
        let mut found = Preflight::default();
        let target = self.check_target(asked, &mut found)?;
        if let Some(target) = &target {
            self.check_trust(target, &mut found).await?;
        }
        let repository = target.as_ref().map(|t| t.repository_id.as_str());
        let definition = self.check_definition(asked, repository, &mut found)?;
        let (Some(target), Some(definition)) = (target, definition) else {
            return Ok((found, None));
        };

        if let Some(place) = &target.place {
            self.check_review(place, &definition, &mut found)?;
        }
        let writes = definition.steps.iter().find(|(_, step)| step.writes());
        if let (Some((step, _)), Some(place)) = (writes, &target.place) {
            match has_uncommitted_changes(&place.worktree).await {
                Ok(false) => {}
                Ok(true) => found.about(
                    code::UNCOMMITTED_CHANGES,
                    Some(step),
                    None,
                    "the workspace has changes that are not committed, and the workflow would \
                     commit them as its own",
                ),
                Err(e) => found.add(
                    code::CHANGES_UNKNOWN,
                    format!("could not look for changes that are not committed: {e}"),
                ),
            }
        }
        let needs_commit = definition.steps.iter().find(|(_, step)| match step {
            Step::Agents(step) => step.choose.is_some(),
            Step::Gate(gate) => gate.approves_commit(),
            _ => false,
        });
        if let (Some((step, _)), Some(place)) = (needs_commit, &target.place)
            && self.head(place).await.is_none()
        {
            found.about(
                code::NO_COMMIT,
                Some(step),
                None,
                "the branch has no commit that can be read, and the step needs one",
            );
        }
        for (name, step) in &definition.steps {
            if !supported(step) {
                found.about(
                    code::STEP_NOT_SUPPORTED,
                    Some(name),
                    None,
                    "this version of Claudette cannot run this kind of step yet",
                );
            }
        }
        self.check_pull_request(&target, &definition, &mut found)
            .await?;
        let mut bots = self.check_bots(&target, &definition, &mut found).await?;
        self.check_choosers(&target, &definition, &mut bots, &mut found)
            .await?;
        let workflow = Workflow::new(definition).ok();
        let ready = target.place.zip(workflow).map(|(place, workflow)| Ready {
            place,
            workflow,
            approval: found.approval.clone(),
            bots,
        });
        Ok((found, ready))
    }

    /// Whether the pull request at the end can be opened at all, as far as that
    /// is known now: better than after hours of work.
    async fn check_pull_request(
        &self,
        target: &Target,
        definition: &Definition,
        found: &mut Preflight,
    ) -> Done {
        let mut steps = definition.steps.iter();
        let step = steps.find(|(_, step)| matches!(step, Step::Scm(_)) && supported(step));
        let Some((step, _)) = step else {
            return Ok(());
        };
        let Some(repo) = self.open()?.get_repository(&target.repository_id)? else {
            return Ok(());
        };
        let remote = repo.default_remote.as_deref();
        let about = |found: &mut Preflight, code, why: String| {
            found.about(code, Some(step), None, why);
        };
        let provider = self.find_provider(&repo.id, &repo.path, remote).await;
        if !matches!(provider, Err(NoProvider::NoRemote(_)))
            && let Err((code, why)) = check_branch(&repo, target.place.as_ref()).await
        {
            about(found, code, why);
        }
        match provider {
            Err(none) => about(found, none.code(), none.to_string()),
            Ok(name) => {
                if self.not_signed_in(&name, &repo.id, &repo.path).await {
                    let why = format!("nobody is signed in to the provider `{name}`");
                    about(found, code::PROVIDER_NOT_SIGNED_IN, why);
                }
            }
        }
        Ok(())
    }

    /// What a workflow may not do in a workspace for somebody else's pull
    /// request: edit files, push, or run a command, which runs what their branch
    /// makes of it.
    fn check_review(&self, place: &Place, definition: &Definition, found: &mut Preflight) -> Done {
        if self.open()?.review_link_row(&place.workspace.id)?.is_none() {
            return Ok(());
        }
        let mut steps = definition.steps.iter();
        let about = steps.find_map(|(name, step)| match step {
            step if step.writes() => Some((name, "the step edits files")),
            Step::Command(_) => Some((name, "the step runs a command")),
            Step::Scm(_) => Some((name, "the step pushes the branch")),
            _ => None,
        });
        if let Some((step, does)) = about {
            found.about(
                code::REVIEW_WORKSPACE,
                Some(step),
                None,
                format!("{does}, and this workspace is for reviewing a pull request"),
            );
        }
        Ok(())
    }

    /// The workspace and the chat, or the repository of a new workspace.
    fn check_target(
        &self,
        asked: &PreflightWorkflow,
        found: &mut Preflight,
    ) -> Done<Option<Target>> {
        let db = self.open()?;
        let Some(workspace_id) = asked.workspace_id.as_deref() else {
            return check_repository(&db, asked, found);
        };
        let workspaces = db.list_workspaces()?;
        let workspace = workspaces.into_iter().find(|w| w.id == workspace_id);
        let Some(workspace) = workspace else {
            found.add(code::WORKSPACE_NOT_FOUND, "the workspace does not exist");
            return Ok(None);
        };
        let place = Place::awake_or_not(&db, workspace)?;
        // Read here, so that no caller can claim it.
        let trust = bots::trust::of_workspace(&db, workspace_id);
        if place.is_none() {
            found.add(
                code::WORKSPACE_UNAVAILABLE,
                "the workspace is archived or has no files",
            );
        }
        if let Some(run) = db.active_workflow_in(workspace_id)? {
            found.add_active(run);
        }
        if let Some(chat) = &asked.chat_session_id {
            let chat = db.get_chat_session(chat)?;
            match chat.filter(|c| c.workspace_id == workspace_id) {
                None => found.add(code::CHAT_NOT_FOUND, "the workspace has no such chat"),
                Some(chat) if chat.status != SessionStatus::Active => {
                    found.add(code::CHAT_CLOSED, "the chat is closed");
                }
                Some(chat) if db.workflow_session_bot(&chat.id)?.is_some() => {
                    found.add(code::CHAT_OF_BOT, "the chat is a bot's own");
                }
                Some(_) => {}
            }
        }
        Ok(place.map(|place| Target {
            repository_id: place.workspace.repository_id.clone(),
            repo_path: place.repo_path.clone(),
            trust,
            place: Some(place),
        }))
    }

    async fn check_trust(&self, target: &Target, found: &mut Preflight) -> Done {
        let Some(place) = &target.place else {
            return Ok(());
        };
        if target.trust == WorkspaceTrust::Trusted {
            return Ok(());
        }
        let offered = bots::trust::owner_can_allow(&self.open()?, &place.workspace.id);
        // The owner allows the code of a commit, so there has to be one.
        if offered && head_commit(&place.worktree).await.is_ok() {
            found.add(
                code::WORKSPACE_NOT_TRUSTED,
                "the workspace is not trusted to run its code",
            );
        } else {
            found.add(
                code::WORKSPACE_TRUST_UNKNOWN,
                "Claudette cannot tell whether the workspace is trusted to run its code",
            );
        }
        Ok(())
    }

    /// The workflow and its commands. Returns the run's copy of it.
    fn check_definition(
        &self,
        asked: &PreflightWorkflow,
        repository: Option<&str>,
        found: &mut Preflight,
    ) -> Done<Option<Definition>> {
        let db = self.open()?;
        // Read once: what is compared, approved and copied is the same text.
        let listed = match catalog::list(&db, repository) {
            Ok(list) => list.workflows,
            Err(WorkflowCatalogError::RepositoryNotFound(_)) => Vec::new(),
            Err(e) => {
                found.add(code::WORKFLOW_INVALID, e.to_string());
                return Ok(None);
            }
        };
        let wanted = id_key(&asked.workflow_id);
        let named = listed
            .into_iter()
            .filter(|w| w.source == asked.source && id_key(&w.id) == wanted);
        let named: Vec<_> = named.collect();
        let listed = match named.as_slice() {
            [] => {
                found.add(code::WORKFLOW_NOT_FOUND, "there is no such workflow");
                return Ok(None);
            }
            [one] => one,
            // An approval is kept by the id, so it would not say for which.
            _ => {
                let twice = WorkflowCatalogError::IdTwice(asked.workflow_id.clone());
                found.add(code::WORKFLOW_ID_TWICE, twice.to_string());
                return Ok(None);
            }
        };
        if listed.shown_revision.as_deref() != Some(asked.shown_revision.as_str()) {
            found.add(
                code::WORKFLOW_CHANGED,
                "the workflow changed since you opened it",
            );
            return Ok(None);
        }
        let Some(definition) = listed.usable() else {
            let issues: Vec<_> = listed.issues.iter().map(ToString::to_string).collect();
            found.add(code::WORKFLOW_INVALID, issues.join("; "));
            return Ok(None);
        };
        match approval::of(&db, asked.source, repository, definition) {
            Ok(approval) => {
                if !approval.status.may_run() {
                    found.add(
                        code::COMMANDS_NEED_APPROVAL,
                        "the workflow runs commands you have not approved",
                    );
                }
                found.approval = Some(approval);
            }
            Err(e) => found.add(code::COMMANDS_NEED_APPROVAL, e.to_string()),
        }
        if let Some(repository) = repository {
            found.check_commands = check_commands::list(&db, repository, asked.source, definition)?;
        }
        let mut copy = definition.clone();
        for (step, why) in check_commands::replace(&mut copy, &asked.commands) {
            let (code, message) = match why {
                BadReplacement::NotReplaceable => (
                    code::COMMAND_NOT_REPLACEABLE,
                    "the step has no command that can be replaced",
                ),
                BadReplacement::Empty => (code::COMMAND_EMPTY, "the command is empty"),
            };
            found.about(code, Some(&step), None, message);
        }
        if let Err(errors) = Workflow::new(copy.clone()) {
            let errors: Vec<_> = errors.iter().map(ToString::to_string).collect();
            found.add(code::WORKFLOW_INVALID, errors.join("; "));
            return Ok(None);
        }
        Ok(Some(copy))
    }

    /// The bots the steps name, each reported once, at the first step that
    /// names it. Returns their copies.
    async fn check_bots(
        &self,
        target: &Target,
        definition: &Definition,
        found: &mut Preflight,
    ) -> Done<Bots> {
        let mut named: BTreeMap<String, (&str, &str)> = BTreeMap::new();
        for (name, step) in &definition.steps {
            if let Step::Agents(step) = step {
                for bot in &step.agents {
                    named.entry(handle_key(bot)).or_insert((name, bot));
                }
            }
        }
        let mut runnable = BTreeMap::new();
        {
            let db = self.open()?;
            for (key, (step, bot)) in &named {
                match bots::check_run(&db, &target.repository_id, bot, target.trust) {
                    Ok(bot) => {
                        runnable.insert(key.clone(), bot);
                    }
                    Err(refusal) => {
                        if let Some(code) = code_of(&refusal) {
                            found.about(code, Some(step), Some(bot), refusal.to_string());
                        }
                    }
                }
            }
        }
        let own = |bot: &str| runnable.get(&handle_key(bot)).map(RunnableBot::permission);
        for unable in read_only_writers(definition, own) {
            found.about(
                code::BOT_CANNOT_EDIT,
                Some(&unable.step),
                Some(&unable.bot),
                "the step edits files, and the bot may only read",
            );
        }
        let mut copies = Bots::new();
        for (key, runnable) in &runnable {
            let (step, bot) = named[key];
            match self.copy_bot(&target.repo_path, runnable).await {
                Ok(copy) => {
                    copies.insert(copy.bot.handle.clone(), copy.to_value()?);
                }
                Err(StartError::Store(e)) => return Err(e),
                Err(error) => {
                    let code = match &error {
                        StartError::Instructions { .. } => code::BOT_INSTRUCTIONS,
                        StartError::AgentUnavailable { .. } => code::BOT_AGENT_UNAVAILABLE,
                        _ => code::BOT_INVALID,
                    };
                    found.about(code, Some(step), Some(bot), error.to_string());
                }
            }
        }
        Ok(copies)
    }

    /// The steps whose bots a plugin chooses. The run gets a copy of every bot
    /// that could work here, because only those can be chosen later. One that
    /// could not is no problem: nothing says that it would be chosen.
    async fn check_choosers(
        &self,
        target: &Target,
        definition: &Definition,
        copies: &mut Bots,
        found: &mut Preflight,
    ) -> Done {
        let choosing = definition
            .steps
            .iter()
            .filter_map(|(name, step)| match step {
                Step::Agents(step) => Some((name, step, step.choose.as_deref()?)),
                _ => None,
            });
        let choosing: Vec<(&String, &AgentsStep, &str)> = choosing.collect();
        if choosing.is_empty() {
            return Ok(());
        }
        let registry = self.env.plugins().await;
        for (name, _, choose) in &choosing {
            if let Err(why) = can_choose(&registry, choose) {
                found.about(code::PLUGIN_MISSING, Some(name), None, why);
            }
        }
        let others = self.runnable_bots(target, copies)?;
        for runnable in &others {
            if let Ok(copy) = self.copy_bot(&target.repo_path, runnable).await {
                copies.insert(copy.bot.handle.clone(), copy.to_value()?);
            }
        }
        let db = self.open()?;
        for (name, step, _) in &choosing {
            let could = copies.keys().any(|bot| {
                let only = std::slice::from_ref(bot);
                let step = (name.as_str(), *step);
                let repository = &target.repository_id;
                let fits = match &target.place {
                    Some(place) => {
                        routing::check_in_workflow(&db, &place.workspace, step, copies, only)
                    }
                    None => routing::check_in_new_workspace(&db, repository, step, copies, only),
                };
                fits.is_ok()
            });
            if !could {
                found.about(
                    code::NO_BOT_TO_CHOOSE,
                    Some(name),
                    None,
                    "no bot here could work at this step",
                );
            }
        }
        Ok(())
    }

    /// The bots that may run here and have no copy yet.
    fn runnable_bots(&self, target: &Target, copies: &Bots) -> Done<Vec<RunnableBot>> {
        let db = self.open()?;
        let Ok(listed) = effective::list(&db, Some(&target.repository_id)) else {
            return Ok(Vec::new());
        };
        let mut found: BTreeMap<String, RunnableBot> = BTreeMap::new();
        for listed in listed.bots {
            let handle = &listed.entry.handle;
            if copy_of(copies, handle).is_none()
                && let Ok(bot) = bots::check_run(&db, &target.repository_id, handle, target.trust)
            {
                found.insert(handle_key(handle), bot);
            }
        }
        Ok(found.into_values().collect())
    }
}

/// A new workspace holds the repository's own code, so it counts as trusted,
/// as it will once it is made.
fn check_repository(
    db: &Database,
    asked: &PreflightWorkflow,
    found: &mut Preflight,
) -> Done<Option<Target>> {
    let repository = match &asked.repository_id {
        Some(id) => db.get_repository(id)?,
        None => None,
    };
    let Some(repository) = repository else {
        found.add(code::REPOSITORY_NOT_FOUND, "the repository does not exist");
        return Ok(None);
    };
    Ok(Some(Target {
        repository_id: repository.id,
        repo_path: repository.path,
        trust: WorkspaceTrust::Trusted,
        place: None,
    }))
}

fn can_choose(registry: &PluginRegistry, choose: &str) -> Result<(), String> {
    let plugin = Chooser::of(registry, choose).plugin;
    registry
        .can_decide_agents(&plugin)
        .map_err(|e| e.to_string())
}

/// `None` for a workspace that is not trusted, which is reported once.
fn code_of(refusal: &BotRefusal) -> Option<&'static str> {
    Some(match refusal {
        BotRefusal::UnknownBot { .. } => code::BOT_UNKNOWN,
        BotRefusal::Invalid { .. } => code::BOT_INVALID,
        BotRefusal::WorkspaceNotTrusted { .. } => return None,
        BotRefusal::NeedsApproval { .. } => code::BOT_NEEDS_APPROVAL,
        BotRefusal::ApprovalOutdated { .. } => code::BOT_APPROVAL_OUTDATED,
        BotRefusal::ApprovedBotGone { .. } => code::BOT_APPROVED_GONE,
        BotRefusal::Unreadable { .. } => code::BOTS_UNREADABLE,
    })
}
