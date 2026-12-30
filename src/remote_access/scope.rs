//! What part of this machine a remote caller may see (issue #1126).
//!
//! A caller's [`Scope`] is the whole machine (own devices, paired
//! devices) or the workspaces and repositories a person grant names.
//! Scoping is default deny for anything narrower than the whole machine:
//!
//! - every remote method has a [`MethodScope`] in [`METHOD_SCOPES`] that
//!   says how its targets are found in the params. A method without one is
//!   refused to a scoped caller, and a test fails while one is missing;
//! - every forwarded event has an [`EventScope`] in [`EVENT_SCOPES`]. An
//!   event without one never reaches a scoped caller;
//! - listing results (`load_initial_data`, `list_workspaces`, ...) are
//!   rebuilt from known fields only ([`filter_result`]).
//!
//! An id the params name in several spellings (`chat_session_id` and
//! `session_id`, `repository_id` and `repo_id`) is checked under every
//! spelling present, because hosts disagree on which one wins. An unknown
//! id is refused with the same message as one outside the scope, so a
//! guest cannot probe for what exists.
//!
//! What a grant does not confine: a terminal or an agent started in a
//! granted workspace runs as the host user, and can reach outside its
//! worktree like any process the host user starts.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::AccessDenied;
use crate::db::{Database, ScopedWorkspaceRow};

/// What part of this machine a caller may see.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Scope {
    /// Everything: own devices and paired devices.
    Machine,
    /// Only these workspaces, and every workspace (now or later) of these
    /// repositories. Empty sets: nothing at all.
    Granted {
        workspaces: BTreeSet<String>,
        repositories: BTreeSet<String>,
    },
    /// Nothing (the default: a caller nobody granted anything).
    #[default]
    Nothing,
}

impl Scope {
    pub fn is_machine(&self) -> bool {
        matches!(self, Scope::Machine)
    }

    /// Whether `workspace` (of `repository`) is in scope.
    pub fn allows_workspace_of(&self, workspace: &str, repository: &str) -> bool {
        match self {
            Scope::Machine => true,
            Scope::Granted {
                workspaces,
                repositories,
            } => workspaces.contains(workspace) || repositories.contains(repository),
            Scope::Nothing => false,
        }
    }

    /// Whether repository-level operations on `repository` (creating a
    /// workspace in it) are in scope. A workspace grant does not cover its
    /// repository.
    pub fn allows_repository(&self, repository: &str) -> bool {
        match self {
            Scope::Machine => true,
            Scope::Granted { repositories, .. } => repositories.contains(repository),
            Scope::Nothing => false,
        }
    }
}

/// How a remote method's targets are found, for a caller whose scope is
/// not the whole machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodScope {
    /// Returns nothing about workspaces or repositories.
    NoHostData,
    /// Lists what exists; the result is filtered ([`filter_result`]).
    Listing,
    /// `workspace_id` must be in scope.
    Workspace,
    /// `repository_id` / `repo_id` must be a granted repository.
    Repository,
    /// `chat_session_id` / `session_id` must belong to a workspace in scope.
    Chat,
    /// `worktree_path` must be the worktree of a workspace in scope.
    Worktree,
    /// Opens a terminal: `workspace_id` in scope, and `cwd`, if given,
    /// inside its worktree.
    Terminal,
    /// `pty_id` must be a terminal this session opened.
    OwnTerminal,
    /// `attachment_id` must belong to a message of a workspace in scope.
    Attachment,
    /// Never for a scoped caller: machine-wide state, arbitrary host
    /// paths, or ids hosts look up across the whole machine.
    MachineOnly,
}

/// Every remote method's scope rule. Tests fail while a method in
/// [`super::methods::REMOTE_METHODS`] has no row here.
pub const METHOD_SCOPES: &[(&str, MethodScope)] = &[
    ("capabilities", MethodScope::NoHostData),
    ("version", MethodScope::NoHostData),
    ("load_initial_data", MethodScope::Listing),
    ("list_repositories", MethodScope::Listing),
    ("list_workspaces", MethodScope::Listing),
    ("list_chat_sessions", MethodScope::Workspace),
    ("get_chat_session", MethodScope::Chat),
    ("get_chat_snapshot", MethodScope::Chat),
    ("load_chat_history", MethodScope::Chat),
    ("load_completed_turns", MethodScope::Chat),
    ("load_attachments_for_session", MethodScope::Chat),
    ("load_attachment_data", MethodScope::Attachment),
    ("load_diff_files", MethodScope::Workspace),
    ("load_file_diff", MethodScope::Worktree),
    ("load_commit_file_diff", MethodScope::Worktree),
    ("get_subagent_runs", MethodScope::Chat),
    ("resolve_subagent_model", MethodScope::Chat),
    ("list_session_additional_dirs", MethodScope::Chat),
    ("list_chat_child_processes", MethodScope::Chat),
    ("list_child_runs", MethodScope::Chat),
    ("clear_attention", MethodScope::Chat),
    // A chat named with it must be in that workspace, or the host drops it.
    ("presence.update", MethodScope::Workspace),
    ("presence.leave", MethodScope::NoHostData),
    // `mentioned_files` are confined to the session's worktree by the
    // hosts; inline attachments carry no ids.
    ("send_chat_message", MethodScope::Chat),
    ("steer_queued_chat_message", MethodScope::Chat),
    // `tool_use_id`, `task_id` and child-run `id` are looked up inside the
    // named chat's own state by every host.
    ("submit_agent_answer", MethodScope::Chat),
    ("create_chat_session", MethodScope::Workspace),
    ("rename_chat_session", MethodScope::Chat),
    ("submit_agent_approval", MethodScope::Chat),
    ("submit_plan_approval", MethodScope::Chat),
    ("stop_agent", MethodScope::Chat),
    ("stop_agent_background_task", MethodScope::Chat),
    ("request_child_run_stop", MethodScope::Chat),
    ("reset_agent_session", MethodScope::Chat),
    ("archive_chat_session", MethodScope::Chat),
    ("prepare_cross_harness_migration", MethodScope::Chat),
    ("spawn_pty", MethodScope::Terminal),
    // Hosts look terminals up machine-wide (the local user's included).
    ("write_pty", MethodScope::OwnTerminal),
    ("resize_pty", MethodScope::OwnTerminal),
    ("close_pty", MethodScope::OwnTerminal),
    ("create_workspace", MethodScope::Repository),
    ("archive_workspace", MethodScope::Workspace),
    ("restore_workspace", MethodScope::Workspace),
    // Grant the agent arbitrary host directories.
    ("add_session_additional_dir", MethodScope::MachineOnly),
    ("remove_session_additional_dir", MethodScope::MachineOnly),
    ("clear_session_additional_dirs", MethodScope::MachineOnly),
    ("refresh_claude_flags", MethodScope::MachineOnly),
    ("scm.detect_provider", MethodScope::Repository),
    ("plugin.list", MethodScope::MachineOnly),
    ("get_app_setting", MethodScope::MachineOnly),
    ("read_plan_file", MethodScope::MachineOnly),
    ("set_app_setting", MethodScope::MachineOnly),
    ("delete_workspaces_bulk", MethodScope::MachineOnly),
    ("allow_workspace_code", MethodScope::MachineOnly),
    ("workspace_code_head", MethodScope::MachineOnly),
    ("create_review_workspace", MethodScope::MachineOnly),
    ("schedule_wakeup", MethodScope::MachineOnly),
    ("routine.create", MethodScope::MachineOnly),
    ("routine.update", MethodScope::MachineOnly),
    ("routine.list", MethodScope::MachineOnly),
    ("routine.delete", MethodScope::MachineOnly),
    ("routine.run", MethodScope::MachineOnly),
    ("routine.pause", MethodScope::MachineOnly),
    ("routine.resume", MethodScope::MachineOnly),
    ("plugin.invoke", MethodScope::MachineOnly),
    ("child_run.start", MethodScope::MachineOnly),
    ("child_run.update", MethodScope::MachineOnly),
    ("child_run.finish", MethodScope::MachineOnly),
    ("child_run.poll", MethodScope::MachineOnly),
    // A factory spans a repository's workspaces and chats (its lead, its
    // workers, its reviewers) and is named by a factory, task, run or
    // proposal id that no grant names, so none of its methods can be
    // confined to a grant (D65).
    ("factory_list", MethodScope::MachineOnly),
    ("factory_get", MethodScope::MachineOnly),
    ("factory_status", MethodScope::MachineOnly),
    ("factory_runs", MethodScope::MachineOnly),
    ("factory_roles", MethodScope::MachineOnly),
    ("factory_events", MethodScope::MachineOnly),
    ("factory_usage", MethodScope::MachineOnly),
    ("factory_insights", MethodScope::MachineOnly),
    ("factory_overview", MethodScope::MachineOnly),
    ("factory_task_review_rounds", MethodScope::MachineOnly),
    ("factory_get_overview", MethodScope::MachineOnly),
    ("factory_task_story", MethodScope::MachineOnly),
    ("factory_portfolio", MethodScope::MachineOnly),
    ("factory_proposal_get", MethodScope::MachineOnly),
    ("factory_proposal_list", MethodScope::MachineOnly),
    ("factory_create", MethodScope::MachineOnly),
    ("factory_update_settings", MethodScope::MachineOnly),
    ("factory_pause", MethodScope::MachineOnly),
    ("factory_resume", MethodScope::MachineOnly),
    ("factory_complete", MethodScope::MachineOnly),
    ("factory_archive", MethodScope::MachineOnly),
    ("factory_task_create", MethodScope::MachineOnly),
    ("factory_task_update", MethodScope::MachineOnly),
    ("factory_task_move", MethodScope::MachineOnly),
    ("factory_task_block", MethodScope::MachineOnly),
    ("factory_task_restart", MethodScope::MachineOnly),
    ("factory_task_link", MethodScope::MachineOnly),
    ("factory_backlog_reorder", MethodScope::MachineOnly),
    ("factory_run_spawn", MethodScope::MachineOnly),
    ("factory_run_resume", MethodScope::MachineOnly),
    ("factory_run_stop", MethodScope::MachineOnly),
    ("factory_review_spawn", MethodScope::MachineOnly),
    ("factory_run_report", MethodScope::MachineOnly),
    ("factory_run_nudge", MethodScope::MachineOnly),
    ("factory_decision_record", MethodScope::MachineOnly),
    ("factory_owner_action_add", MethodScope::MachineOnly),
    ("factory_owner_action_complete", MethodScope::MachineOnly),
    ("factory_lesson_record", MethodScope::MachineOnly),
    ("factory_task_request_changes", MethodScope::MachineOnly),
    ("factory_describe_review_loop", MethodScope::MachineOnly),
    ("factory_review_loop_answer", MethodScope::MachineOnly),
    ("factory_review_loop_override", MethodScope::MachineOnly),
    ("factory_link_pr", MethodScope::MachineOnly),
    ("factory_validate_setup", MethodScope::MachineOnly),
    ("factory_setup_estimate", MethodScope::MachineOnly),
    ("factory_proposal_dismiss", MethodScope::MachineOnly),
    ("factory_proposal_clear_refusal", MethodScope::MachineOnly),
];

/// The scope rule of `method`, `None` when it has none (refused to a
/// scoped caller). Mobile area methods declare theirs in their area
/// (`crate::model::capabilities`).
pub fn method_scope(method: &str) -> Option<MethodScope> {
    METHOD_SCOPES
        .iter()
        .find(|(name, _)| *name == method)
        .map(|(_, rule)| *rule)
        .or_else(|| crate::model::capabilities::area_method(method).map(|m| m.scope))
}

/// The kind of id an event payload key holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdKind {
    Workspace,
    Chat,
}

/// How a forwarded event is matched to a scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventScope {
    /// Carries nothing about the host (sent by the transport itself).
    NoHostData,
    /// These payload keys name what the event is about. At least one must
    /// be present, and every one present must be in scope.
    Ids(&'static [(&'static str, IdKind)]),
    /// `pty_id` must be a terminal this session opened.
    OwnTerminal,
    /// Never for a scoped caller.
    MachineOnly,
}

const WS: IdKind = IdKind::Workspace;
const CHAT: IdKind = IdKind::Chat;

/// Every forwarded event's scope rule. Tests fail while an event in
/// [`super::events::REMOTE_EVENTS`] has no row here.
pub const EVENT_SCOPES: &[(&str, EventScope)] = &[
    // `session_id` is the chat id here (an alias for mobile clients).
    (
        "agent-stream",
        EventScope::Ids(&[
            ("workspace_id", WS),
            ("chat_session_id", CHAT),
            ("session_id", CHAT),
        ]),
    ),
    (
        "agent-permission-prompt",
        EventScope::Ids(&[("workspace_id", WS), ("chat_session_id", CHAT)]),
    ),
    (
        "agent-background-task",
        EventScope::Ids(&[("workspace_id", WS), ("chat_session_id", CHAT)]),
    ),
    // Carries only a terminal-tab id.
    ("agent-task-output", EventScope::MachineOnly),
    (
        "agent-attachment-created",
        EventScope::Ids(&[("workspace_id", WS), ("chat_session_id", CHAT)]),
    ),
    (
        "agent-conclusion-created",
        EventScope::Ids(&[("workspace_id", WS), ("chat_session_id", CHAT)]),
    ),
    // The chat id under `session_id`.
    (
        "subagent-run-updated",
        EventScope::Ids(&[("session_id", CHAT)]),
    ),
    (
        "subagent-control-resolved",
        EventScope::Ids(&[("chat_session_id", CHAT)]),
    ),
    (
        "subagent-runs-invalidated",
        EventScope::Ids(&[("session_id", CHAT)]),
    ),
    (
        crate::process_watch::EVENT_NAME,
        EventScope::Ids(&[("chat_session_id", CHAT)]),
    ),
    (
        "child-run-updated",
        EventScope::Ids(&[("session_id", CHAT)]),
    ),
    (
        "checkpoint-created",
        EventScope::Ids(&[("workspace_id", WS), ("chat_session_id", CHAT)]),
    ),
    (
        "chat-turn-started",
        EventScope::Ids(&[("workspaceId", WS), ("chatSessionId", CHAT)]),
    ),
    (
        "chat-turn-settings",
        EventScope::Ids(&[("workspaceId", WS), ("chatSessionId", CHAT)]),
    ),
    (
        "chat-system-message",
        EventScope::Ids(&[("workspace_id", WS), ("chat_session_id", CHAT)]),
    ),
    // A ChatSession: the chat id is `id`; `session_id` is the agent CLI's
    // own id, not a chat id.
    (
        "chat-session-created",
        EventScope::Ids(&[("id", CHAT), ("workspace_id", WS)]),
    ),
    (
        "chat-session-archived",
        EventScope::Ids(&[("id", CHAT), ("workspace_id", WS)]),
    ),
    ("session-renamed", EventScope::Ids(&[("session_id", CHAT)])),
    (
        "workspace-renamed",
        EventScope::Ids(&[("workspace_id", WS)]),
    ),
    (
        "workspaces-changed",
        EventScope::Ids(&[("workspace_id", WS)]),
    ),
    // The workspace's pull request and its last review.
    (
        "workspace-scm-link-updated",
        EventScope::Ids(&[("workspace_id", WS)]),
    ),
    (
        "workspace_env_progress",
        EventScope::Ids(&[("workspace_id", WS)]),
    ),
    (
        "workflow-activity-status",
        EventScope::Ids(&[("workspace_id", WS), ("chat_session_id", CHAT)]),
    ),
    (
        crate::transport::EVENTS_DROPPED_EVENT,
        EventScope::NoHostData,
    ),
    (
        crate::ops::inbox::INBOX_CHANGED_EVENT,
        EventScope::Ids(&[("workspace_id", WS)]),
    ),
    // One event per workspace; the chats its participants are in all
    // belong to that workspace (the host drops any other).
    (
        crate::presence::PRESENCE_EVENT,
        EventScope::Ids(&[("workspace_id", WS)]),
    ),
    ("pty-output", EventScope::OwnTerminal),
    ("pty-exit", EventScope::OwnTerminal),
    // Names a factory, which no grant can name (see the factory methods).
    ("factory-updated", EventScope::MachineOnly),
];

/// The scope rule of `event`, `None` when it has none (never sent to a
/// scoped caller).
pub fn event_scope(event: &str) -> Option<EventScope> {
    EVENT_SCOPES
        .iter()
        .find(|(name, _)| *name == event)
        .map(|(_, rule)| *rule)
}

/// Where scoping looks ids up. [`Database`] answers directly;
/// [`CachedLookup`] remembers what does not change (a chat's workspace, a
/// workspace's repository) for event filtering.
pub trait ScopeLookup {
    /// The repository of workspace `id`, `None` when there is no such
    /// workspace.
    fn workspace_repository(&mut self, id: &str) -> Option<String>;
    /// The workspace of chat session `id`.
    fn chat_workspace(&mut self, id: &str) -> Option<String>;
}

impl ScopeLookup for &Database {
    fn workspace_repository(&mut self, id: &str) -> Option<String> {
        self.scope_workspace(id)
            .ok()
            .flatten()
            .map(|w| w.repository_id)
    }

    fn chat_workspace(&mut self, id: &str) -> Option<String> {
        self.scope_chat_workspace(id).ok().flatten()
    }
}

/// Most ids a [`CachedLookup`] remembers before starting over.
const CACHE_LIMIT: usize = 4096;

/// How long a [`CachedLookup`] remembers that an id was not found. Short:
/// a chat or workspace created just now must not stay hidden, but a burst
/// of events about an unknown id should not open the database for each.
const MISS_TTL: Duration = Duration::from_secs(2);

/// A [`ScopeLookup`] over a database path that opens the database only on
/// a cache miss. Found ids are remembered (a chat's workspace and a
/// workspace's repository never change, and a deleted row's events still
/// place correctly); ids not found are remembered for [`MISS_TTL`].
#[derive(Debug)]
pub struct CachedLookup {
    db_path: Option<PathBuf>,
    repository_of: HashMap<String, String>,
    workspace_of: HashMap<String, String>,
    missing: HashMap<String, Instant>,
    miss_ttl: Duration,
}

impl CachedLookup {
    /// `None`: every lookup fails (nothing is in scope).
    pub fn new(db_path: Option<PathBuf>) -> Self {
        Self {
            db_path,
            repository_of: HashMap::new(),
            workspace_of: HashMap::new(),
            missing: HashMap::new(),
            miss_ttl: MISS_TTL,
        }
    }

    /// [`Self::new`] remembering misses for `ttl` instead (tests).
    pub fn with_miss_ttl(mut self, ttl: Duration) -> Self {
        self.miss_ttl = ttl;
        self
    }

    fn with_db<T>(&self, f: impl FnOnce(&Database) -> Option<T>) -> Option<T> {
        let db = Database::open(self.db_path.as_ref()?).ok()?;
        f(&db)
    }

    fn remember(map: &mut HashMap<String, String>, key: &str, value: &str) {
        if map.len() >= CACHE_LIMIT {
            map.clear();
        }
        map.insert(key.to_string(), value.to_string());
    }

    /// Whether `key` was looked up and not found a moment ago.
    fn recently_missing(&mut self, key: &str) -> bool {
        match self.missing.get(key) {
            Some(at) if at.elapsed() < self.miss_ttl => true,
            Some(_) => {
                self.missing.remove(key);
                false
            }
            None => false,
        }
    }

    fn remember_missing(&mut self, key: String) {
        if self.missing.len() >= CACHE_LIMIT {
            self.missing.clear();
        }
        self.missing.insert(key, Instant::now());
    }

    fn lookup(
        &mut self,
        kind: &str,
        id: &str,
        find: impl FnOnce(&Database) -> Option<String>,
        cached: impl Fn(&Self) -> Option<String>,
        store: impl FnOnce(&mut Self, &str),
    ) -> Option<String> {
        if let Some(v) = cached(self) {
            return Some(v);
        }
        let key = format!("{kind}:{id}");
        if self.recently_missing(&key) {
            return None;
        }
        match self.with_db(find) {
            Some(found) => {
                store(self, &found);
                Some(found)
            }
            None => {
                self.remember_missing(key);
                None
            }
        }
    }
}

impl ScopeLookup for CachedLookup {
    fn workspace_repository(&mut self, id: &str) -> Option<String> {
        self.lookup(
            "workspace",
            id,
            |db| {
                db.scope_workspace(id)
                    .ok()
                    .flatten()
                    .map(|w| w.repository_id)
            },
            |me| me.repository_of.get(id).cloned(),
            |me, found| Self::remember(&mut me.repository_of, id, found),
        )
    }

    fn chat_workspace(&mut self, id: &str) -> Option<String> {
        self.lookup(
            "chat",
            id,
            |db| db.scope_chat_workspace(id).ok().flatten(),
            |me| me.workspace_of.get(id).cloned(),
            |me, found| Self::remember(&mut me.workspace_of, id, found),
        )
    }
}

fn not_granted(detail: impl Into<String>) -> AccessDenied {
    AccessDenied::NotGranted {
        detail: detail.into(),
    }
}

/// The values of every key in `keys` present in `params`. A present key
/// that is not a non-empty string is refused; so is none being present.
fn ids<'a>(params: &'a Value, keys: &[&str], what: &str) -> Result<Vec<&'a str>, AccessDenied> {
    let mut out = Vec::new();
    for key in keys {
        match params.get(*key) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if !s.is_empty() => out.push(s.as_str()),
            Some(_) => return Err(not_granted(format!("{key} is not a valid {what} id"))),
        }
    }
    if out.is_empty() {
        return Err(not_granted(format!("the request names no {what}")));
    }
    Ok(out)
}

const WORKSPACE_KEYS: &[&str] = &["workspace_id", "workspaceId"];
const REPOSITORY_KEYS: &[&str] = &["repository_id", "repositoryId", "repo_id"];
const CHAT_KEYS: &[&str] = &["chat_session_id", "session_id", "chatSessionId"];
const ATTACHMENT_KEYS: &[&str] = &["attachment_id", "attachmentId"];

fn workspace_in_scope(scope: &Scope, lookup: &mut dyn ScopeLookup, id: &str) -> bool {
    // A workspace granted by id is in scope without a lookup, so an
    // event about it still arrives once its row is gone (deleted).
    if let Scope::Granted { workspaces, .. } = scope
        && workspaces.contains(id)
    {
        return true;
    }
    lookup
        .workspace_repository(id)
        .is_some_and(|repo| scope.allows_workspace_of(id, &repo))
}

fn chat_in_scope(scope: &Scope, lookup: &mut dyn ScopeLookup, id: &str) -> bool {
    lookup
        .chat_workspace(id)
        .is_some_and(|ws| workspace_in_scope(scope, lookup, &ws))
}

/// What a scope check needs besides the database: which terminals the
/// calling session opened.
pub struct ScopeEnv<'a> {
    pub db: &'a Database,
    pub owns_pty: &'a dyn Fn(u64) -> bool,
}

/// Whether a caller with `scope` may make this call. The whole machine
/// may make any; anything narrower is checked against the method's
/// [`MethodScope`], and a method without one is refused.
///
/// May rewrite params: a terminal with no `cwd` gets its worktree written
/// in, so every host starts it there.
pub fn check_call(
    scope: &Scope,
    env: &ScopeEnv<'_>,
    method: &str,
    params: &mut Value,
) -> Result<(), AccessDenied> {
    if scope.is_machine() {
        return Ok(());
    }
    let Some(rule) = method_scope(method) else {
        return Err(not_granted(format!(
            "{method} is not available to people this machine is shared with"
        )));
    };
    let mut lookup = env.db;
    let workspace_refused = || not_granted("that workspace is not shared with you");
    match rule {
        MethodScope::NoHostData | MethodScope::Listing => Ok(()),
        MethodScope::Workspace => {
            for id in ids(params, WORKSPACE_KEYS, "workspace")? {
                if !workspace_in_scope(scope, &mut lookup, id) {
                    return Err(workspace_refused());
                }
            }
            Ok(())
        }
        MethodScope::Repository => {
            for id in ids(params, REPOSITORY_KEYS, "repository")? {
                if !scope.allows_repository(id) {
                    return Err(not_granted("that repository is not shared with you"));
                }
            }
            Ok(())
        }
        MethodScope::Chat => {
            for id in ids(params, CHAT_KEYS, "chat")? {
                if !chat_in_scope(scope, &mut lookup, id) {
                    return Err(not_granted("that chat is not shared with you"));
                }
            }
            Ok(())
        }
        MethodScope::Attachment => {
            for id in ids(params, ATTACHMENT_KEYS, "attachment")? {
                let in_scope = env
                    .db
                    .scope_attachment_workspace(id)
                    .ok()
                    .flatten()
                    .is_some_and(|ws| workspace_in_scope(scope, &mut lookup, &ws));
                if !in_scope {
                    return Err(not_granted("that attachment is not shared with you"));
                }
            }
            Ok(())
        }
        MethodScope::Worktree => {
            // Git reads a pathspec's magic (`:(top)`, `:!`) and globs
            // (`*`, `?`, `[`), which match files the caller did not name
            // (another commit's, another branch's).
            if let Some(file) = params.get("file_path").and_then(Value::as_str)
                && file.contains([':', '*', '?', '['])
            {
                return Err(not_granted("that file name is not supported"));
            }
            let path = params
                .get("worktree_path")
                .and_then(Value::as_str)
                .unwrap_or("");
            scoped_worktree(scope, env.db, path).map(|_| ())
        }
        MethodScope::Terminal => {
            let mut worktree = None;
            for id in ids(params, WORKSPACE_KEYS, "workspace")? {
                let row = env.db.scope_workspace(id).ok().flatten();
                let Some(row) = row.filter(|w| scope.allows_workspace_of(&w.id, &w.repository_id))
                else {
                    return Err(workspace_refused());
                };
                let Some(wt) = row.worktree_path.as_deref().and_then(canonical) else {
                    return Err(not_granted("that workspace has no worktree"));
                };
                if worktree.as_ref().is_some_and(|w| *w != wt) {
                    return Err(workspace_refused());
                }
                worktree = Some(wt);
            }
            let worktree = worktree.ok_or_else(workspace_refused)?;
            match params.get("cwd") {
                None | Some(Value::Null) => {}
                Some(Value::String(cwd)) if cwd.is_empty() => {}
                Some(Value::String(cwd)) => {
                    return match canonical(cwd) {
                        Some(c) if c.starts_with(&worktree) && c.is_dir() => Ok(()),
                        _ => Err(not_granted("the terminal must start inside the workspace")),
                    };
                }
                Some(_) => return Err(not_granted("cwd is not a path")),
            }
            // No cwd: hosts disagree on the default (one uses the
            // process's own directory), so name the worktree.
            if let Some(obj) = params.as_object_mut() {
                obj.insert(
                    "cwd".into(),
                    Value::String(worktree.to_string_lossy().into_owned()),
                );
            }
            Ok(())
        }
        MethodScope::OwnTerminal => match params.get("pty_id").and_then(Value::as_u64) {
            Some(id) if (env.owns_pty)(id) => Ok(()),
            _ => Err(not_granted("that terminal was not opened by this session")),
        },
        MethodScope::MachineOnly => Err(not_granted(format!(
            "{method} needs access to the whole machine"
        ))),
    }
}

fn canonical(path: &str) -> Option<PathBuf> {
    std::fs::canonicalize(Path::new(path)).ok()
}

/// The canonical worktree of the in-scope workspace at `worktree_path`.
pub fn scoped_worktree(
    scope: &Scope,
    db: &Database,
    worktree_path: &str,
) -> Result<PathBuf, AccessDenied> {
    let refused = || not_granted("that workspace is not shared with you");
    let wanted = canonical(worktree_path).ok_or_else(refused)?;
    let workspaces = db.scope_workspaces().map_err(|_| refused())?;
    workspaces
        .iter()
        .filter(|w| scope.allows_workspace_of(&w.id, &w.repository_id))
        .filter_map(|w| w.worktree_path.as_deref().and_then(canonical))
        .find(|p| *p == wanted)
        .ok_or_else(refused)
}

/// The workspaces and repositories a scope makes visible right now.
#[derive(Debug, Default)]
struct Visible {
    workspaces: HashSet<String>,
    repositories: HashSet<String>,
}

impl Visible {
    /// A repository is visible when it is granted or holds a visible
    /// workspace (so the workspace can be shown under it).
    fn of(scope: &Scope, all: &[ScopedWorkspaceRow]) -> Self {
        let mut v = Visible::default();
        if let Scope::Granted { repositories, .. } = scope {
            v.repositories.extend(repositories.iter().cloned());
        }
        for w in all {
            if scope.allows_workspace_of(&w.id, &w.repository_id) {
                v.workspaces.insert(w.id.clone());
                v.repositories.insert(w.repository_id.clone());
            }
        }
        v
    }
}

/// The repository fields a scoped caller receives. Left out: the host
/// path (`path` is sent empty, since clients expect the field), setup and
/// archive scripts, custom instructions, branch-rename preferences and
/// declared inputs.
pub const REPOSITORY_FIELDS: &[&str] = &[
    "id",
    "name",
    "path_slug",
    "icon",
    "created_at",
    "sort_order",
    "base_branch",
    "default_remote",
    "path_valid",
];

/// The workspace fields a scoped caller receives. Left out: the values
/// given for the repository's declared inputs (`input_values`). The
/// worktree path stays: diff requests name the workspace by it.
pub const WORKSPACE_FIELDS: &[&str] = &[
    "id",
    "repository_id",
    "name",
    "branch_name",
    "worktree_path",
    "status",
    "agent_status",
    "status_line",
    "created_at",
    "sort_order",
    "sleeping",
    "code_trust",
];

/// Keep only `fields` of each object in `items` (an array), and set each
/// of `blank` to an empty string.
fn project(items: Value, fields: &[&str], blank: &[&str]) -> Value {
    let Value::Array(items) = items else {
        return Value::Array(Vec::new());
    };
    Value::Array(
        items
            .into_iter()
            .filter_map(|item| {
                let Value::Object(map) = item else {
                    return None;
                };
                let mut out: Map<String, Value> = map
                    .into_iter()
                    .filter(|(k, _)| fields.contains(&k.as_str()))
                    .collect();
                for key in blank {
                    out.insert((*key).into(), json!(""));
                }
                Some(Value::Object(out))
            })
            .collect(),
    )
}

fn keep_items(value: Option<&Value>, keep: impl Fn(&Value) -> bool) -> Value {
    Value::Array(
        value
            .and_then(Value::as_array)
            .map(|a| a.iter().filter(|v| keep(v)).cloned().collect())
            .unwrap_or_default(),
    )
}

fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The result a scoped caller receives. Listing results are rebuilt from
/// known fields only, keeping what is in scope; every other result is
/// already confined by [`check_call`], and only a `workspace` it answers with
/// (a new or a restored one) is reduced to the fields of the listing.
pub fn filter_result(scope: &Scope, db: &Database, method: &str, mut result: Value) -> Value {
    if scope.is_machine() {
        return result;
    }
    if method_scope(method) != Some(MethodScope::Listing) {
        if let Some(workspace) = result.get_mut("workspace") {
            project_workspace(workspace);
        }
        return result;
    }
    let all = db.scope_workspaces().unwrap_or_default();
    let v = Visible::of(scope, &all);
    let repo_ok = |r: &Value| v.repositories.contains(str_field(r, "id"));
    let ws_ok = |w: &Value| v.workspaces.contains(str_field(w, "id"));
    let by_ws = |x: &Value| v.workspaces.contains(str_field(x, "workspace_id"));
    match method {
        "list_repositories" => project(
            keep_items(Some(&result), repo_ok),
            REPOSITORY_FIELDS,
            &["path"],
        ),
        "list_workspaces" => project(keep_items(Some(&result), ws_ok), WORKSPACE_FIELDS, &[]),
        "load_initial_data" => {
            let mut out = Map::new();
            out.insert(
                "repositories".into(),
                project(
                    keep_items(result.get("repositories"), repo_ok),
                    REPOSITORY_FIELDS,
                    &["path"],
                ),
            );
            out.insert(
                "workspaces".into(),
                project(
                    keep_items(result.get("workspaces"), ws_ok),
                    WORKSPACE_FIELDS,
                    &[],
                ),
            );
            // A host path; nothing a guest needs.
            out.insert("worktree_base_dir".into(), json!(""));
            let branches: Map<String, Value> = result
                .get("default_branches")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter(|(repo, _)| v.repositories.contains(*repo))
                        .map(|(k, b)| (k.clone(), b.clone()))
                        .collect()
                })
                .unwrap_or_default();
            out.insert("default_branches".into(), Value::Object(branches));
            out.insert(
                "last_messages".into(),
                keep_items(result.get("last_messages"), by_ws),
            );
            // Desktop-only fields: kept (filtered) when the host sent them.
            for key in ["scm_cache", "workspace_scm_links"] {
                if result.get(key).is_some() {
                    out.insert(key.into(), keep_items(result.get(key), by_ws));
                }
            }
            if result.get("manual_workspace_order_repo_ids").is_some() {
                out.insert(
                    "manual_workspace_order_repo_ids".into(),
                    keep_items(result.get("manual_workspace_order_repo_ids"), |r| {
                        r.as_str().is_some_and(|r| v.repositories.contains(r))
                    }),
                );
            }
            Value::Object(out)
        }
        "get_workspace_churn" => keep_items(Some(&result), by_ws),
        crate::model::capabilities::inbox::GET_INBOX => {
            crate::ops::inbox::filter_for_scope(result, |ws| v.workspaces.contains(ws))
        }
        // A listing this function does not know how to filter: nothing.
        _ => Value::Null,
    }
}

/// One workspace as `list_workspaces` gives it to a scoped caller. `null` (a
/// deleted one) stays `null`.
fn project_workspace(workspace: &mut Value) {
    let row = Value::Array(vec![workspace.take()]);
    *workspace = match project(row, WORKSPACE_FIELDS, &[]) {
        Value::Array(mut rows) => rows.pop().unwrap_or(Value::Null),
        _ => Value::Null,
    };
}

/// The `{"event", "payload"}` envelope as a caller with `scope` receives it,
/// once [`event_in_scope`] let it through: a workspace in it has the fields
/// `list_workspaces` gives that caller, and no others.
pub fn project_event<'e>(scope: &Scope, envelope: &'e Value) -> Cow<'e, Value> {
    if scope.is_machine() || envelope.pointer("/payload/workspace").is_none() {
        return Cow::Borrowed(envelope);
    }
    let mut out = envelope.clone();
    if let Some(workspace) = out.pointer_mut("/payload/workspace") {
        project_workspace(workspace);
    }
    Cow::Owned(out)
}

/// Whether a caller with `scope` may receive the `{"event", "payload"}`
/// envelope. The whole machine receives everything its role allows;
/// anything narrower needs the event's [`EventScope`] to place it in scope.
pub fn event_in_scope(
    scope: &Scope,
    lookup: &mut dyn ScopeLookup,
    owns_pty: &dyn Fn(u64) -> bool,
    envelope: &Value,
) -> bool {
    if scope.is_machine() {
        return true;
    }
    let event = envelope.get("event").and_then(Value::as_str).unwrap_or("");
    let payload = envelope.get("payload").unwrap_or(&Value::Null);
    match event_scope(event) {
        None | Some(EventScope::MachineOnly) => false,
        Some(EventScope::NoHostData) => true,
        Some(EventScope::OwnTerminal) => payload
            .get("pty_id")
            .and_then(Value::as_u64)
            .is_some_and(owns_pty),
        Some(EventScope::Ids(keys)) => {
            let mut named = 0;
            for (key, kind) in keys {
                let Some(value) = payload.get(*key) else {
                    continue;
                };
                let Some(id) = value.as_str().filter(|s| !s.is_empty()) else {
                    return false;
                };
                named += 1;
                let ok = match kind {
                    IdKind::Workspace => workspace_in_scope(scope, lookup, id),
                    IdKind::Chat => chat_in_scope(scope, lookup, id),
                };
                if !ok {
                    return false;
                }
            }
            named > 0
        }
    }
}
