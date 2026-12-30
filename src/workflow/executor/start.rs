//! Starting bots: every check comes before anything is written.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde_json::json;

use super::super::Workflow;
use super::super::format::{ASK_OWNER, Combine, Report};
use super::super::store::{self, Bots, NewRun, StoreError};
use super::bot::BotCopy;
use super::{Executor, Place, report};
use crate::agent_host::BackendCheck;
use crate::bots::model::handle_key;
use crate::bots::{self, BotRefusal, BotSource, RunnableBot};
use crate::factory::briefs::builtin_brief;
use crate::factory::command_prompts::command_name;
use crate::factory::recipe::{APPEND_BUILTIN_PREFIX, SkillLookup, non_empty};
use crate::model::{PromptSource, RecipeAgent, SessionStatus};

/// Goes before a repository bot's instructions. An agent runs a slash command
/// only at the very start of a message, so text the owner approved cannot turn
/// into a command file the branch changed.
pub(super) const REPOSITORY_LINE: &str = "Your instructions, from this repository:";

/// Bots to run together, about one message of a chat.
#[derive(Debug, Clone)]
pub struct StartBots {
    pub workspace_id: String,
    /// The chat the owner called them from.
    pub chat_session_id: String,
    pub chat_message_id: Option<String>,
    pub message: Option<String>,
    pub quote: Option<String>,
    pub handles: Vec<String>,
}

/// Why bots were not started. Nothing was saved.
#[derive(Debug)]
pub enum StartError {
    WorkspaceNotFound,
    /// It is archived or has no worktree.
    WorkspaceUnavailable,
    ChatNotFound,
    ChatClosed,
    /// The chat is a bot's own. Bots cannot start bots.
    CalledFromBot,
    NoBots,
    DuplicateBot {
        handle: String,
    },
    /// Neither a message nor a quote.
    NothingAsked,
    Refused(BotRefusal),
    /// It edits files, and the workspace was made to review a pull request,
    /// where every session is read-only.
    ReviewWorkspace {
        handle: String,
    },
    /// It edits files, so it runs on its own.
    EditsWithOthers {
        handle: String,
    },
    /// The skill or command it uses does not exist, or this agent cannot run
    /// it.
    Instructions {
        handle: String,
        message: String,
    },
    AgentUnavailable {
        handle: String,
        message: String,
    },
    /// The workspace could not be woken.
    StillAsleep(String),
    Store(StoreError),
}

impl StartError {
    /// A stable code for the UI to branch on.
    pub fn code(&self) -> &'static str {
        match self {
            Self::WorkspaceNotFound | Self::ChatNotFound => "not_found",
            Self::WorkspaceUnavailable | Self::StillAsleep(_) => "workspace_unavailable",
            Self::ChatClosed => "chat_closed",
            Self::CalledFromBot => "bot_called_from_bot",
            Self::NoBots | Self::DuplicateBot { .. } | Self::NothingAsked => "invalid",
            Self::Refused(refusal) => match refusal {
                BotRefusal::UnknownBot { .. } => "bot_unknown",
                BotRefusal::Invalid { .. } => "bot_invalid",
                BotRefusal::WorkspaceNotTrusted { .. } => "bot_workspace_not_trusted",
                BotRefusal::NeedsApproval { .. } => "bot_needs_approval",
                BotRefusal::ApprovalOutdated { .. } => "bot_approval_outdated",
                BotRefusal::ApprovedBotGone { .. } => "bot_approved_gone",
                BotRefusal::Unreadable { .. } => "bots_unreadable",
            },
            Self::ReviewWorkspace { .. } => "bot_review_workspace",
            Self::EditsWithOthers { .. } => "bot_edits_alone",
            Self::Instructions { .. } => "bot_instructions",
            Self::AgentUnavailable { .. } => "bot_agent_unavailable",
            Self::Store(e) => e.code(),
        }
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WorkspaceNotFound => write!(f, "the workspace does not exist"),
            Self::WorkspaceUnavailable => write!(f, "the workspace is archived or has no files"),
            Self::ChatNotFound => write!(f, "the workspace has no such chat"),
            Self::ChatClosed => write!(f, "the chat is closed"),
            Self::CalledFromBot => write!(f, "bots cannot start bots"),
            Self::NoBots => write!(f, "no bot was named"),
            Self::DuplicateBot { handle } => write!(f, "bot {handle:?} is named twice"),
            Self::NothingAsked => write!(f, "there is no message for the bot"),
            Self::Refused(refusal) => write!(f, "{refusal}"),
            Self::ReviewWorkspace { handle } => write!(
                f,
                "bot {handle:?} edits files, and this workspace is for reviewing a pull request"
            ),
            Self::EditsWithOthers { handle } => write!(
                f,
                "bot {handle:?} edits files, so it cannot be called together with other bots"
            ),
            Self::Instructions { handle, message } => {
                write!(f, "bot {handle:?} cannot get its instructions: {message}")
            }
            Self::AgentUnavailable { handle, message } => {
                write!(f, "bot {handle:?} has no agent it can run on: {message}")
            }
            Self::StillAsleep(e) => write!(f, "the workspace could not be woken: {e}"),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for StartError {}

impl From<StoreError> for StartError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<rusqlite::Error> for StartError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

type Started<T> = Result<T, StartError>;

impl Executor {
    /// Check and save a run of the named bots, and return its id. They begin
    /// with [`Executor::drive`].
    ///
    /// Only the owner starts bots, in the app. No agent tool, IPC method or
    /// paired client may call this; a test checks who does.
    pub async fn start_bots(&self, start: StartBots) -> Started<String> {
        let (place, runnable) = self.check_start(&start)?;
        let mut copies = Vec::new();
        for bot in &runnable {
            copies.push(self.copy_bot(&place, bot).await?);
        }
        let base = place.base_branch().await;
        // Read last, so the run starts at the commit the branch has now.
        let (commit, _) = self.host.branch_shas(&place.worktree, &base).await;

        let workflow = one_step(&copies)?;
        let mut bots = Bots::new();
        for copy in &copies {
            let json = serde_json::to_value(copy).map_err(|e| {
                StoreError::Database(rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
            })?;
            bots.insert(copy.bot.handle.clone(), json);
        }
        // Before the run is saved: a run in a sleeping workspace is stopped.
        let woken = self.env.wake(&start.workspace_id).await;
        woken.map_err(StartError::StillAsleep)?;
        self.runtime.add_origin(&start.chat_session_id);
        let run = {
            let db = self.open()?;
            store::start_run(
                &db,
                &NewRun {
                    workspace_id: &start.workspace_id,
                    chat_session_id: &start.chat_session_id,
                    chat_message_id: start.chat_message_id.as_deref(),
                    message: start.message.as_deref(),
                    quote: start.quote.as_deref(),
                    workflow: &workflow,
                    bots: &bots,
                    commit: commit.as_deref(),
                },
            )?
        };
        self.env.run_updated(&run);
        Ok(run)
    }

    pub(super) fn check_start(&self, start: &StartBots) -> Started<(Place, Vec<RunnableBot>)> {
        let db = self.open()?;
        let workspaces = db.list_workspaces()?;
        let workspace = workspaces
            .into_iter()
            .find(|w| w.id == start.workspace_id)
            .ok_or(StartError::WorkspaceNotFound)?;
        let place = Place::awake_or_not(&db, workspace)?.ok_or(StartError::WorkspaceUnavailable)?;
        let chat = db
            .get_chat_session(&start.chat_session_id)?
            .filter(|c| c.workspace_id == start.workspace_id)
            .ok_or(StartError::ChatNotFound)?;
        if chat.status != SessionStatus::Active {
            return Err(StartError::ChatClosed);
        }
        if db.workflow_session_bot(&chat.id)?.is_some() {
            return Err(StartError::CalledFromBot);
        }
        if non_empty(&start.message).is_none() && non_empty(&start.quote).is_none() {
            return Err(StartError::NothingAsked);
        }
        if start.handles.is_empty() {
            return Err(StartError::NoBots);
        }
        // Read here, so that no caller can claim it.
        let trust = bots::trust::of_workspace(&db, &place.workspace.id);
        let mut seen = HashSet::new();
        let mut runnable = Vec::new();
        for handle in &start.handles {
            if !seen.insert(handle_key(handle)) {
                return Err(StartError::DuplicateBot {
                    handle: handle.clone(),
                });
            }
            let bot = bots::check_run(&db, &place.workspace, handle, trust)
                .map_err(StartError::Refused)?;
            if bots::refused_in_review(&db, &place.workspace.id, bot.permission())? {
                let handle = bot.bot().handle.clone();
                return Err(StartError::ReviewWorkspace { handle });
            }
            if bot.permission().edits_files() && start.handles.len() > 1 {
                let handle = bot.bot().handle.clone();
                return Err(StartError::EditsWithOthers { handle });
            }
            runnable.push(bot);
        }
        Ok((place, runnable))
    }

    pub(super) async fn copy_bot(&self, place: &Place, runnable: &RunnableBot) -> Started<BotCopy> {
        let bot = runnable.bot();
        let handle = || bot.handle.clone();
        let agent = self.usable_agent(runnable).await?;
        let instructions = self
            .instructions(Path::new(&place.repo_path), runnable, &agent)
            .map_err(|message| StartError::Instructions {
                handle: handle(),
                message,
            })?;
        let instructions = match runnable.source() {
            BotSource::Repository => from_repository(&instructions),
            BotSource::App | BotSource::Builtin => instructions,
        };
        Ok(BotCopy {
            bot: bot.clone(),
            source: runnable.source(),
            agent,
            instructions,
        })
    }

    /// The bot's agent, or its first fallback that works when that one is
    /// known not to. An error that says nothing definite never changes the
    /// model.
    async fn usable_agent(&self, runnable: &RunnableBot) -> Started<RecipeAgent> {
        let bot = runnable.bot();
        let unavailable = |message| StartError::AgentUnavailable {
            handle: bot.handle.clone(),
            message,
        };
        let mut why = None;
        for agent in std::iter::once(&bot.agent).chain(&bot.fallback) {
            let found = self
                .host
                .check_agent(agent.backend_id.as_deref(), agent.model.as_deref())
                .await;
            match found {
                BackendCheck::Usable => return Ok(agent.clone()),
                BackendCheck::Unavailable(message) => why = why.or(Some(message)),
                BackendCheck::Error(message) => return Err(unavailable(message)),
            }
        }
        Err(unavailable(why.unwrap_or_default()))
    }

    fn instructions(
        &self,
        repo: &Path,
        runnable: &RunnableBot,
        agent: &RecipeAgent,
    ) -> Result<String, String> {
        let source = &runnable.bot().instructions;
        let known = |name: &str| match self.host.skills(repo).has_skill(name) {
            true => Ok(()),
            false => Err(format!("there is no skill or command {name:?}")),
        };
        // The order `recipe::render` picks a source in.
        let main = if let Some(text) = runnable.instruction_text() {
            text
        } else if let Some(text) = non_empty(&source.inline) {
            text.to_string()
        } else if let Some(name) = non_empty(&source.skill) {
            let name = name.trim_start_matches('/');
            known(name)?;
            format!(
                "Use the `{name}` skill (`/{name}`) for this task. Load it the way your harness \
                 loads skills, and follow it."
            )
        } else if let Some(name) = command_name(source) {
            known(&name)?;
            if self.env.lacks_slash_commands(agent) {
                self.host
                    .command_text(repo, &name)
                    .ok_or_else(|| format!("this agent cannot run /{name}, and it has no file"))?
            } else {
                format!("/{name}")
            }
        } else {
            brief(non_empty(&source.builtin).unwrap_or_default())?
        };
        with_append(main, source)
    }
}

fn brief(name: &str) -> Result<String, String> {
    builtin_brief(name)
        .map(|text| text.trim_end().to_string())
        .ok_or_else(|| format!("there is no built-in brief {name:?}"))
}

fn with_append(main: String, source: &PromptSource) -> Result<String, String> {
    let append = match non_empty(&source.append) {
        None => return Ok(main),
        Some(text) => match text.strip_prefix(APPEND_BUILTIN_PREFIX).map(str::trim) {
            Some("") => return Ok(main),
            Some(name) => brief(name)?,
            None => text.to_string(),
        },
    };
    Ok(format!("{main}\n\n{append}"))
}

fn from_repository(instructions: &str) -> String {
    format!("{REPOSITORY_LINE}\n\n{instructions}")
}

/// Whether `copy` has the text of the skill or command file that `now` was
/// approved with. True for a bot that names no file: its text is in the bot.
pub(in crate::workflow) fn has_text_of(copy: &BotCopy, now: &RunnableBot) -> bool {
    let Some(text) = now.instruction_text() else {
        return true;
    };
    let expected = with_append(text, &now.bot().instructions);
    expected.is_ok_and(|text| copy.instructions == from_repository(&text))
}

/// A workflow with one step that runs the bots together, and ends whatever
/// they answer.
///
/// Several bots answer together or not at all: one that fails is tried once
/// more, and then the owner is asked. A bot on its own gets neither. Its
/// failure ends the run with the reason, and calling it again is the owner's
/// choice.
pub(super) fn one_step(copies: &[BotCopy]) -> Started<Workflow> {
    let report = report::step_report(copies.iter().map(|c| c.bot.answer_format));
    let on: serde_json::Map<_, _> = report
        .outcomes()
        .iter()
        .map(|outcome| (outcome.to_string(), json!("done")))
        .collect();
    let handles: Vec<&str> = copies.iter().map(|c| c.bot.handle.as_str()).collect();
    let edits = copies.iter().any(BotCopy::edits_files);
    let access = if edits { "write" } else { "read" };
    let several = copies.len() > 1;
    let (retry, then) = if several {
        (1, ASK_OWNER)
    } else {
        (0, "failed")
    };
    let combine = (several && report == Report::Findings).then_some(Combine::Findings);
    let definition = json!({
        "version": 1,
        "id": "bots",
        "start": "ask",
        "defaults": { "failed": { "retry": retry, "then": then } },
        "steps": {
            "ask": { "type": "agents", "stage": "in_flight", "use": handles,
                     "access": access, "report": report, "combine": combine, "on": on },
            "done": { "type": "end", "stage": "done" },
            "failed": { "type": "end", "stage": "done" },
        }
    });
    Workflow::from_value(definition).map_err(|e| StoreError::Definition(e).into())
}
