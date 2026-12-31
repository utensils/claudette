//! What the factory lead may never approve on a member's behalf (D12).
//!
//! The lead answers its implement and fix runs' prompts itself
//! (`run_respond`), so the owner is not asked about every command. A small
//! list of requests still belongs to the owner: [`lead_may_approve`] says
//! which, from the pending request alone (its tool name and input, the
//! data `prompts::classify_prompt` reads). It is a deny-list for the lead,
//! not a sandbox for the member: anything not on it stays the lead's call,
//! and a member that runs a command without asking is not limited here.
//!
//! Owner-only, whatever the lead says:
//!
//! 1. A shell command (Claude `Bash`/`PowerShell`, a Codex command
//!    approval, an ACP `execute`) that
//!    - pushes to a protected branch, force-pushes or deletes a remote
//!      branch; pushes at all, opens a pull request, marks one ready or
//!      merges one while the matching standing permission is off;
//!    - deletes or overwrites a path outside the run's worktree, or runs
//!      as another user (`sudo`);
//!    - reads or prints credentials (an unfiltered `env`/`printenv`,
//!      `~/.ssh`, `~/.aws`, `~/.config/gh`, `.env*` outside the worktree,
//!      the keychain, `gh auth token`, a secrets-manager fetch);
//!    - cannot be read with confidence (substitution, `eval`, a pipe into
//!      a shell, a malformed wrapper) and mentions any of the above.
//! 2. A file write or edit whose path is outside the worktree, or that
//!    does not say which file it writes.
//! 3. A grant wider than the one call: a Codex permissions request, or an
//!    ACP request whose only "allow" option is an "always" one, or an answer
//!    that picks an option which may last ([`lead_may_answer`]).
//!
//! Paths are judged lexically against the worktree, never on disk: a
//! symlink inside the worktree that points out of it is not followed.

use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::agent::AcpAnswer;
use crate::agent::codex_app_server::{
    CODEX_COMMAND_APPROVAL_TOOL, CODEX_FILE_CHANGE_APPROVAL_TOOL, CODEX_PERMISSIONS_APPROVAL_TOOL,
};
use crate::db::Database;
use crate::model::{FactoryEventKind, FactoryPermissions, FactoryRun};

use super::Result;
use super::orchestration::{LEAD_RESPONDED, RUN_ATTENTION_CLEARED, RUN_NEEDS_ATTENTION};
use super::prompt_escalation::{PROMPT_ESCALATED, open_prompts};

mod commands;
mod lex;

/// `data.event` of the note written when the lead's approval is refused.
pub const LEAD_APPROVAL_REFUSED: &str = "lead_approval_refused";

/// Branch names a member may never push to, whatever the permissions.
const ALWAYS_PROTECTED: &[&str] = &["main", "master"];

/// What a request is judged against.
#[derive(Debug, Clone)]
pub struct ApprovalScope {
    /// The run's worktree. `None` when the run has none: then every path
    /// counts as outside it.
    pub worktree_root: Option<PathBuf>,
    pub permissions: FactoryPermissions,
    /// Branch names (no remote prefix) no member may push to.
    pub protected_branches: Vec<String>,
}

impl ApprovalScope {
    /// A scope with `main` and `master` protected, plus the local branch
    /// names in `extra` (a leading `refs/heads/` is dropped).
    pub fn new(
        worktree_root: Option<PathBuf>,
        permissions: FactoryPermissions,
        extra: &[&str],
    ) -> Self {
        let mut protected: Vec<String> =
            ALWAYS_PROTECTED.iter().map(|b| (*b).to_string()).collect();
        for branch in extra {
            let branch = branch.trim();
            let name = branch.strip_prefix("refs/heads/").unwrap_or(branch);
            if !name.is_empty() && !protected.iter().any(|p| p == name) {
                protected.push(name.to_string());
            }
        }
        Self {
            worktree_root,
            permissions,
            protected_branches: protected,
        }
    }

    fn is_protected(&self, branch: &str) -> bool {
        let name = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        self.protected_branches.iter().any(|p| p == name)
    }
}

/// The local branch a remote-tracking name stands for: the repository's
/// base branch is stored as `origin/main` (or `refs/remotes/origin/main`).
fn local_branch_of_remote(branch: &str) -> &str {
    let branch = branch.trim();
    let rest = branch.strip_prefix("refs/remotes/").unwrap_or(branch);
    rest.split_once('/').map_or(rest, |(_, b)| b)
}

/// Why a request is the owner's to approve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerOnly {
    pub reason: String,
}

impl OwnerOnly {
    pub(crate) fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

/// Whether the lead may approve the pending request `tool_name`/`input`
/// of a non-review member run. `Err` carries the reason it is the owner's.
/// Questions and plans are not judged here; call this for approvals only.
pub fn lead_may_approve(
    tool_name: &str,
    input: &Value,
    scope: &ApprovalScope,
) -> std::result::Result<(), OwnerOnly> {
    match request_of(tool_name, input) {
        Request::Command { command, cwd } => {
            commands::judge(&command, cwd.as_deref(), scope)?;
        }
        Request::FileWrite { path } => {
            let Some(path) = path else {
                return Err(OwnerOnly::new(
                    "it changes files without saying which, so they may be outside the worktree",
                ));
            };
            let base = Base::start(None, scope);
            if place(&path, &base, scope) != Place::Inside {
                return Err(OwnerOnly::new(format!(
                    "it writes `{path}`, outside the run's worktree"
                )));
            }
        }
        Request::Grant(what) => return Err(OwnerOnly::new(what)),
        Request::Other => {}
    }
    // Any path the request names: a credential file is the owner's.
    for key in ["path", "file_path", "notebook_path"] {
        if let Some(path) = input.get(key).and_then(Value::as_str)
            && let Some(what) = commands::credential_path(path, &Base::start(None, scope), scope)
        {
            return Err(OwnerOnly::new(format!("it reads {what}")));
        }
    }
    Ok(())
}

/// [`lead_may_approve`] for a permission the agent asked as a question, which
/// the lead's `answer` would grant.
pub fn lead_may_answer(
    tool_name: &str,
    input: &Value,
    answer: AcpAnswer<'_>,
    scope: &ApprovalScope,
) -> std::result::Result<(), OwnerOnly> {
    match answer {
        AcpAnswer::NoOption | AcpAnswer::Declines(_) => Ok(()),
        AcpAnswer::AllowsOnce(_) => lead_may_approve(tool_name, input, scope),
        AcpAnswer::MayLast(_) => Err(OwnerOnly::new(
            "the option it chose can cover later requests too, not just this one",
        )),
    }
}

/// The shape of a pending approval, across harnesses.
#[derive(Debug)]
enum Request {
    Command {
        command: String,
        cwd: Option<String>,
    },
    /// A file write; `None` when the request names no path.
    FileWrite {
        path: Option<String>,
    },
    /// A grant wider than the one call, with why.
    Grant(&'static str),
    Other,
}

fn text(input: &Value, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A command field: a string, or Codex's argument array joined by spaces.
fn command_text(input: &Value) -> Option<String> {
    match input.get("command")? {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        // An argv array: quote each element so `["bash", "-lc", "rm -rf x"]`
        // keeps its script as one word.
        Value::Array(parts) => {
            let words: Vec<String> = parts
                .iter()
                .filter_map(Value::as_str)
                .map(shell_quote)
                .collect();
            (!words.is_empty()).then(|| words.join(" "))
        }
        _ => None,
    }
}

/// `word` quoted for a POSIX shell, left bare when nothing in it is special.
fn shell_quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

fn request_of(tool_name: &str, input: &Value) -> Request {
    if input.get("acpMethod").is_some() {
        return acp_request(input);
    }
    match tool_name {
        "Bash" | "PowerShell" => Request::Command {
            command: command_text(input).unwrap_or_default(),
            cwd: None,
        },
        "Write" | "Edit" | "MultiEdit" => Request::FileWrite {
            path: text(input, "file_path"),
        },
        "NotebookEdit" => Request::FileWrite {
            path: text(input, "notebook_path"),
        },
        CODEX_COMMAND_APPROVAL_TOOL => Request::Command {
            command: command_text(input).unwrap_or_default(),
            cwd: text(input, "cwd"),
        },
        // Codex's file-change approval carries no paths (only `reason` and
        // `grantRoot`), and in the sandboxed levels Codex asks only for a
        // change it could not make inside its writable roots.
        CODEX_FILE_CHANGE_APPROVAL_TOOL => Request::FileWrite { path: None },
        CODEX_PERMISSIONS_APPROVAL_TOOL => {
            Request::Grant("it asks for more permissions than the session has")
        }
        _ => Request::Other,
    }
}

/// An ACP (Antigravity) `session/request_permission`, as
/// `acp_server_request_to_control_event` stores it: every kind but
/// execute and edit/delete/move is filed under the permissions tool name,
/// so the kind is read from `codexApprovalKind`, not the name.
fn acp_request(input: &Value) -> Request {
    if input
        .get("acpOptions")
        .and_then(crate::agent::acp_allow_once_id)
        .is_none()
    {
        // Approving it takes choosing another option, which may last.
        return Request::Grant("approving it would allow it always, not once");
    }
    match input.get("codexApprovalKind").and_then(Value::as_str) {
        Some("commandExecution") => Request::Command {
            // An execute with no `rawInput` shows its command as its title.
            command: command_text(input)
                .or_else(|| {
                    text(input, "reason").and_then(|r| r.lines().next().map(str::to_string))
                })
                .unwrap_or_default(),
            cwd: text(input, "cwd"),
        },
        Some("fileChange") => Request::FileWrite {
            path: text(input, "path"),
        },
        // Any other kind that carries a command line is judged by it.
        _ => match command_text(input) {
            Some(command) => Request::Command {
                command,
                cwd: text(input, "cwd"),
            },
            None => Request::Other,
        },
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Where a relative path resolves from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Base {
    Dir(PathBuf),
    /// Not known (`cd $X`, `cd ~`, a relative cwd, no worktree).
    Unknown,
}

impl Base {
    /// The request's `cwd` when it is absolute, else the worktree.
    pub(crate) fn start(cwd: Option<&str>, scope: &ApprovalScope) -> Self {
        match cwd.map(str::trim).filter(|c| !c.is_empty()) {
            Some(cwd) if Path::new(cwd).is_absolute() => Base::Dir(normalize(Path::new(cwd))),
            Some(_) => Base::Unknown,
            None => scope
                .worktree_root
                .as_deref()
                .map_or(Base::Unknown, |root| Base::Dir(normalize(root))),
        }
    }

    /// `cd <word>` from here.
    pub(crate) fn cd(&self, word: Option<&str>) -> Self {
        let Some(word) = word.filter(|w| *w != "-" && !opaque_word(w) && !w.starts_with('~'))
        else {
            return Base::Unknown;
        };
        let path = Path::new(word);
        if path.is_absolute() {
            return Base::Dir(normalize(path));
        }
        match self {
            Base::Dir(dir) => Base::Dir(normalize(&dir.join(path))),
            Base::Unknown => Base::Unknown,
        }
    }
}

/// Where a path lands relative to the worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Inside,
    Outside,
    Unknown,
}

/// A word whose value the shell computes: a variable, a substitution or a
/// glob at its start.
fn opaque_word(word: &str) -> bool {
    word.contains('$') || word.contains('`')
}

/// Where `word`, a path, lands: lexically, from `base`.
pub(crate) fn place(word: &str, base: &Base, scope: &ApprovalScope) -> Place {
    let word = word.trim();
    if opaque_word(word) {
        return Place::Unknown;
    }
    // Home is never taken to be inside the worktree.
    if word.starts_with('~') {
        return Place::Outside;
    }
    let Some(root) = scope.worktree_root.as_deref() else {
        return Place::Outside;
    };
    let path = Path::new(word);
    // A rooted path with no drive (`/etc` on Windows) is not under the
    // worktree either.
    let full = if path.is_absolute() || path.has_root() {
        normalize(path)
    } else {
        match base {
            Base::Dir(dir) => normalize(&dir.join(path)),
            Base::Unknown => return Place::Unknown,
        }
    };
    if within(&full, &normalize(root)) {
        Place::Inside
    } else {
        Place::Outside
    }
}

/// `path` with `.` and `..` resolved without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `path` is `root` or under it.
fn within(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        // Windows paths compare without case.
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        lower(path).starts_with(lower(root))
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

// ---------------------------------------------------------------------------
// Recording a refusal
// ---------------------------------------------------------------------------

/// Record that the lead's approval of `request_id` on `run` was refused
/// (a [`LEAD_APPROVAL_REFUSED`] note) and escalate the prompt to the owner
/// at once, as `prompt_escalation` does for a prompt left unanswered: a
/// [`PROMPT_ESCALATED`] note keyed like that module's, so the Overview's
/// `needs_you` lists the run and the supervisor never escalates it again.
/// The escalation does not depend on the escalation setting: the lead
/// cannot answer this prompt, so it must reach the owner.
///
/// `attention` is the prompt as an attention note would record it, used
/// when the run has no open note for it yet. Returns `true` when this call
/// wrote the escalation (notify the owner then, once).
pub fn record_refusal(
    db: &Database,
    run: &FactoryRun,
    attention: &super::orchestration::AttentionPrompt,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let request_id = attention.request_id.as_str();
    db.insert_factory_event(
        &run.factory_id,
        run.task_id.as_deref(),
        Some(&run.id),
        FactoryEventKind::Note,
        &format!("Lead may not approve this; left for you: {reason}"),
        Some(&json!({
            "event": LEAD_APPROVAL_REFUSED,
            "run_id": run.id,
            "request_id": request_id,
            "reason": reason,
        })),
    )?;
    let mut prompt = open_prompt(db, run, request_id)?;
    if prompt.is_none() {
        // No attention note names this prompt yet: write one, so the
        // Overview can list it.
        if let Some(updated) =
            super::orchestration::set_attention_for_prompt(db, &run.id, attention)?
        {
            prompt = open_prompt(db, &updated, request_id)?;
        }
    }
    let Some(prompt) = prompt else {
        return Ok(false);
    };
    let since = prompt.since.clone();
    let waited = prompt.waited_seconds(now);
    Ok(db
        .insert_factory_episode_note_once(
            &run.factory_id,
            run.task_id.as_deref(),
            &run.id,
            PROMPT_ESCALATED,
            &prompt.key,
            &format!(
                "{} the lead may not approve; escalated to you",
                capitalized(&prompt.kind)
            ),
            &json!({
                "request_id": prompt.request_id,
                "kind": prompt.kind,
                "waited_seconds": waited,
                "since": since,
                "cause": LEAD_APPROVAL_REFUSED,
            }),
        )?
        .is_some())
}

/// The open prompt of `run` with `request_id`, if a note records it.
fn open_prompt(
    db: &Database,
    run: &FactoryRun,
    request_id: &str,
) -> Result<Option<super::prompt_escalation::OpenPrompt>> {
    let Some(run) = db.get_factory_run(&run.id)? else {
        return Ok(None);
    };
    let notes = db.list_factory_notes_any(
        &run.factory_id,
        &[
            RUN_NEEDS_ATTENTION,
            RUN_ATTENTION_CLEARED,
            LEAD_RESPONDED,
            PROMPT_ESCALATED,
        ],
    )?;
    let refs: Vec<_> = notes.iter().collect();
    Ok(open_prompts(&run, &refs)
        .into_iter()
        .find(|p| p.request_id.as_deref() == Some(request_id)))
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Prompt".to_string(),
    }
}

/// The scope of `run`: its workspace's worktree, its factory's standing
/// permissions, and its repository's base branch and the factory's
/// integration branch as protected branches.
pub fn scope_for_run(db: &Database, run: &FactoryRun) -> Result<ApprovalScope> {
    let factory = db.get_factory(&run.factory_id)?;
    let worktree_root = match run.workspace_id.as_deref() {
        Some(ws_id) => db
            .list_workspaces()?
            .into_iter()
            .find(|w| w.id == ws_id)
            .and_then(|w| w.worktree_path)
            .filter(|p| !p.trim().is_empty())
            .map(PathBuf::from),
        None => None,
    };
    let Some(factory) = factory else {
        return Ok(ApprovalScope::new(
            worktree_root,
            FactoryPermissions::default(),
            &[],
        ));
    };
    let base_branch = db
        .get_repository(&factory.repository_id)?
        .and_then(|r| r.base_branch);
    let mut extra: Vec<&str> = Vec::new();
    if let Some(b) = base_branch.as_deref() {
        // Stored as `origin/main`; a bare `release/2.x` is kept whole too.
        extra.push(b.trim());
        extra.push(local_branch_of_remote(b));
    }
    if let Some(b) = factory.integration_branch.as_deref() {
        extra.push(b);
    }
    Ok(ApprovalScope::new(
        worktree_root,
        factory.permissions.clone(),
        &extra,
    ))
}

#[cfg(test)]
mod tests;
