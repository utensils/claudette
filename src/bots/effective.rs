//! The bots of a repository, from all three sources.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::approval::{self, ApprovalStatus};
use super::entry::{BotEntry, RepoBots};
use super::instructions::{self, InstructionFile};
use super::model::{BotPermission, handle_key};
use super::{BotError, WorkspaceTrust, builtin, settings_error, store};
use crate::db::Database;

/// Where a bot comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSource {
    App,
    Builtin,
    Repository,
}

/// Why a built-in that yields to the repository's bot does not run there,
/// although the repository's list has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    /// The repository's bots cannot be read, so it may have its own.
    RepositoryUnreadable,
    /// The owner approved the repository's own bot, which is now gone or has
    /// an unreadable handle. Withdrawing that approval makes this one run.
    ApprovalLeft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListedBot {
    pub source: BotSource,
    #[serde(flatten)]
    pub entry: BotEntry,
    /// The source whose bot has this handle instead of this one.
    pub shadowed_by: Option<BotSource>,
    pub unavailable: Option<Unavailable>,
    pub approval: ApprovalStatus,
    /// The access the bot runs with; `None` while it cannot run.
    pub access: Option<BotPermission>,
    /// What to pass back when approving this repository bot.
    pub fingerprint: Option<String>,
    /// The skill or command file of a repository bot, as `fingerprint` covers
    /// it.
    #[serde(skip)]
    pub instruction_file: Option<InstructionFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BotList {
    /// In order of precedence: app, built-in, repository, and last a built-in
    /// that yields to the repository.
    pub bots: Vec<ListedBot>,
    /// Why the repository's bots could not be read. The others still list.
    pub repository_problem: Option<String>,
    /// The trust of the workspace the list is for, which a repository's bot
    /// needs to run; `None` when it is for no workspace.
    pub workspace_trust: Option<WorkspaceTrust>,
}

impl BotList {
    /// The bot `handle` names, ignoring case. An unusable app bot still
    /// holds its handle, so a different bot never answers in its place.
    pub fn find(&self, handle: &str) -> Option<&ListedBot> {
        let wanted = handle_key(handle);
        self.bots
            .iter()
            .find(|b| !wanted.is_empty() && handle_key(&b.entry.handle) == wanted)
    }
}

fn repository_bots(db: &Database, repository_id: &str) -> Result<(RepoBots, String), BotError> {
    let repo = db
        .get_repository(repository_id)
        .map_err(settings_error)?
        .ok_or_else(|| BotError::RepositoryNotFound(repository_id.to_string()))?;
    let bots = match crate::config::load_config(Path::new(&repo.path)) {
        Ok(config) => config.unwrap_or_default().bots,
        Err(problem) => RepoBots {
            entries: Vec::new(),
            problem: Some(problem),
        },
    };
    Ok((bots, repo.path))
}

/// Every bot, marked by source. Without a repository, only app and built-in
/// bots. A repository's bots are read from its main checkout, not from a
/// workspace, so a branch cannot change them.
pub fn list(db: &Database, repository_id: Option<&str>) -> Result<BotList, BotError> {
    let app = store::load(db)?;
    let (yielding, builtin): (Vec<_>, Vec<_>) = builtin::builtin_bots()
        .into_iter()
        .map(|bot| BotEntry {
            handle: bot.handle.clone(),
            bot: Some(bot),
            issues: Vec::new(),
        })
        .partition(|entry| builtin::yields_to_repository(&entry.handle));
    let (repo, repo_path) = match repository_id {
        Some(id) => repository_bots(db, id)?,
        None => Default::default(),
    };

    let sources = app
        .into_iter()
        .map(|e| (BotSource::App, e))
        .chain(builtin.into_iter().map(|e| (BotSource::Builtin, e)))
        .chain(repo.entries.into_iter().map(|e| (BotSource::Repository, e)))
        .chain(yielding.into_iter().map(|e| (BotSource::Builtin, e)));

    let mut holders: HashMap<String, BotSource> = HashMap::new();
    let mut bots = Vec::new();
    for (source, mut entry) in sources {
        let shadowed_by = (!entry.handle.is_empty())
            .then(|| *holders.entry(handle_key(&entry.handle)).or_insert(source))
            .filter(|holder| *holder != source);
        let mut instruction_file = None;
        if source == BotSource::Repository
            && let Some(bot) = entry.usable()
        {
            match instructions::read(Path::new(&repo_path), &bot.instructions) {
                Ok(file) => instruction_file = file,
                Err(issue) => entry.issues.push(issue),
            }
        }
        let yields = source == BotSource::Builtin && builtin::yields_to_repository(&entry.handle);
        let unavailable = match repository_id {
            Some(_) if yields && repo.problem.is_some() => Some(Unavailable::RepositoryUnreadable),
            Some(id)
                if yields
                    && shadowed_by.is_none()
                    && approval::is_stored(db, id, &entry.handle)? =>
            {
                Some(Unavailable::ApprovalLeft)
            }
            _ => None,
        };
        let (approval, access, fingerprint) = match (source, repository_id, entry.usable()) {
            (BotSource::Repository, Some(id), Some(bot)) => {
                let fingerprint = approval::fingerprint(bot, instruction_file.as_ref());
                let (status, access) = approval::status(db, id, bot, &fingerprint)?;
                (status, access, Some(fingerprint))
            }
            (BotSource::Repository, ..) => (ApprovalStatus::Needed, None, None),
            _ if unavailable.is_some() => (ApprovalStatus::NotNeeded, None, None),
            (_, _, bot) => (ApprovalStatus::NotNeeded, bot.map(|b| b.permission), None),
        };
        bots.push(ListedBot {
            source,
            entry,
            shadowed_by,
            unavailable,
            approval,
            access,
            fingerprint,
            instruction_file,
        });
    }
    Ok(BotList {
        bots,
        repository_problem: repo.problem,
        workspace_trust: None,
    })
}

/// [`list`] for one of the repository's workspaces, with its trust. Leaves out
/// the bots that would edit files where a pull request is reviewed.
pub fn list_for_workspace(
    db: &Database,
    repository_id: Option<&str>,
    workspace_id: &str,
) -> Result<BotList, BotError> {
    let mut list = list(db, repository_id)?;
    // After `list` marked the shadowed bots: a bot left out here still holds
    // its handle, so the one behind it is not offered in its place.
    let mut bots = Vec::with_capacity(list.bots.len());
    for bot in list.bots {
        let refused = match bot.access {
            Some(access) => super::refused_in_review(db, workspace_id, access),
            None => Ok(false),
        };
        if !refused.map_err(settings_error)? {
            bots.push(bot);
        }
    }
    list.bots = bots;
    list.workspace_trust = Some(super::trust::of_workspace(db, workspace_id));
    Ok(list)
}

/// The bot `handle` names in a repository.
pub fn get(
    db: &Database,
    repository_id: Option<&str>,
    handle: &str,
) -> Result<ListedBot, BotError> {
    list(db, repository_id)?
        .find(handle)
        .cloned()
        .ok_or_else(|| BotError::NotFound(handle.to_string()))
}
