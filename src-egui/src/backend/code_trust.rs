//! "Allow for this workspace": let an untrusted workspace's own scripts, env
//! providers and agent config run (`claudette::code_trust`).
//!
//! The banner and paired devices allow directly: a person clicked there. The
//! local socket can't tell a person from an agent that runs the `claudette`
//! CLI, so a request from it waits for an answer in the app ([`ask`]).

use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use claudette::db::Database;
use claudette::model::{CodeTrust, EndReason};
use claudette::ops::code_trust::{self, StopSessions};
use claudette::ops::{OpsHooks, WorkspaceChangeKind};
use claudette::process_tree::ProcessId;
use tokio::sync::oneshot;

use super::lifecycle::EguiHooks;
use super::{Event, Worker, with_db};

/// How long a request from the CLI waits for the user.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone)]
pub enum TrustCmd {
    /// The commit the workspace is on, shown before the user allows it.
    /// Answered with [`TrustUpdate::Head`].
    LoadHead { workspace_id: String },
    /// Only for an explicit user action. Refused when the workspace is no
    /// longer on `head_sha`, the commit the user was shown. Answered with
    /// [`TrustUpdate::Allowed`].
    Allow {
        workspace_id: String,
        head_sha: String,
    },
    /// The user's answer to [`TrustUpdate::Requested`]. Answered with
    /// [`TrustUpdate::Answered`].
    Answer { request_id: String, allowed: bool },
}

#[derive(Debug, Clone)]
pub enum TrustUpdate {
    Head {
        workspace_id: String,
        result: Result<String, String>,
    },
    /// `Ok(true)` when the workspace was untrusted.
    Allowed {
        workspace_id: String,
        result: Result<bool, String>,
    },
    /// The row's `code_trust` as it is stored now, whoever changed it.
    Changed {
        workspace_id: String,
        code_trust: CodeTrust,
    },
    /// The CLI asks to allow a workspace's code: ask the user.
    Requested(AllowRequest),
    /// Answered, or nobody waits for the answer any more.
    RequestClosed { request_id: String },
    /// `Ok(true)` when the workspace was untrusted and is allowed now.
    Answered {
        request_id: String,
        result: Result<bool, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowRequest {
    pub request_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub head_sha: String,
}

fn emit(w: &Worker, update: TrustUpdate) {
    w.emitter.emit(Event::Trust(Box::new(update)));
}

pub async fn dispatch(w: &Worker, cmd: TrustCmd) {
    match cmd {
        TrustCmd::LoadHead { workspace_id } => {
            let result = head(w, &workspace_id).await;
            emit(
                w,
                TrustUpdate::Head {
                    workspace_id,
                    result,
                },
            );
        }
        TrustCmd::Allow {
            workspace_id,
            head_sha,
        } => {
            let result = allow(w, &workspace_id, &head_sha).await;
            emit(
                w,
                TrustUpdate::Allowed {
                    workspace_id,
                    result,
                },
            );
        }
        TrustCmd::Answer {
            request_id,
            allowed,
        } => {
            let result = answer(w, &WAITING, &request_id, allowed).await;
            emit(w, TrustUpdate::Answered { request_id, result });
        }
    }
}

/// The stored state of a workspace. Any failure reads as untrusted.
pub(super) async fn of(w: &Worker, workspace_id: &str) -> CodeTrust {
    let id = workspace_id.to_string();
    with_db(w, move |db| {
        Ok(claudette::code_trust::for_workspace(db, &id))
    })
    .await
    .unwrap_or(CodeTrust::Untrusted)
}

/// Run a core op that holds `&mut Database` across awaits.
pub(super) async fn on_db<T: Send + 'static>(
    w: &Worker,
    op: impl AsyncFnOnce(&mut Database) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let path = w.db_path.clone();
    let handle = tokio::runtime::Handle::current();
    super::blocking(move || {
        let mut db = Database::open(&path).map_err(|e| e.to_string())?;
        handle.block_on(op(&mut db))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn head(w: &Worker, workspace_id: &str) -> Result<String, String> {
    let id = workspace_id.to_string();
    on_db(w, async move |db| {
        code_trust::head(db, &id).await.map_err(|e| e.to_string())
    })
    .await
}

/// Open the gate. Returns whether the workspace was untrusted.
///
/// A running agent keeps the config it started with. Its next turn sees that
/// the gate moved and restarts it on the same conversation.
pub(crate) async fn allow(w: &Worker, workspace_id: &str, head_sha: &str) -> Result<bool, String> {
    let (id, sha) = (workspace_id.to_string(), head_sha.to_string());
    let hooks = TrustHooks(w.clone());
    let (changed, worktree) = on_db(w, async move |db| {
        let changed = code_trust::allow(db, &hooks, &id, &sha)
            .await
            .map_err(|e| e.to_string())?;
        let worktree = db.workspace_code_trust(&id).ok().flatten();
        Ok((changed, worktree.and_then(|(_, path)| path)))
    })
    .await?;
    if let Some(worktree) = worktree {
        super::env_watch::forget(Path::new(&worktree));
        super::settings::workspace::providers::Message::Changed(worktree.into()).send(&w.emitter);
    }
    Ok(changed)
}

/// Tells the window and paired clients about a changed gate. A core op's
/// other changes are announced by whoever creates the workspace.
pub(super) struct TrustHooks(pub Worker);

impl OpsHooks for TrustHooks {
    fn workspace_changed(&self, workspace_id: &str, kind: WorkspaceChangeKind) {
        if kind != WorkspaceChangeKind::CodeTrustChanged {
            return;
        }
        let code_trust = Database::open(&self.0.db_path)
            .and_then(|db| db.workspace_code_trust(workspace_id))
            .ok()
            .flatten()
            .map_or(CodeTrust::Untrusted, |(trust, _)| trust);
        emit(
            &self.0,
            TrustUpdate::Changed {
                workspace_id: workspace_id.to_string(),
                code_trust,
            },
        );
        EguiHooks::emitting(self.0.emitter.clone()).workspace_changed(workspace_id, kind);
    }
}

// ----- requests from the local socket -----

/// How a request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Allowed { changed: bool },
    Failed(String),
    Declined,
    TimedOut,
}

/// The one request waiting for the user. One at a time, so that a program
/// asking again and again can't stack up dialogs.
#[derive(Default)]
struct Waiting(Mutex<Option<(AllowRequest, oneshot::Sender<Answer>)>>);

impl Waiting {
    /// Show `request` through `announce` and wait for its answer.
    async fn ask(
        &self,
        request: AllowRequest,
        timeout: Duration,
        announce: impl FnOnce(&AllowRequest),
    ) -> Result<Answer, String> {
        let (tx, rx) = oneshot::channel();
        {
            let mut slot = self.0.lock().map_err(|e| e.to_string())?;
            if slot.is_some() {
                return Err(
                    "Claudette is already asking you to allow a workspace's code. \
                            Answer that first."
                        .into(),
                );
            }
            *slot = Some((request.clone(), tx));
        }
        announce(&request);
        match tokio::time::timeout(timeout, rx).await {
            Ok(answer) => answer.map_err(|_| "The request was dropped".to_string()),
            Err(_) => {
                self.take(&request.request_id);
                Ok(Answer::TimedOut)
            }
        }
    }

    /// The waiting request with this id, which then no longer waits.
    fn take(&self, request_id: &str) -> Option<(AllowRequest, oneshot::Sender<Answer>)> {
        let mut slot = self.0.lock().ok()?;
        slot.take_if(|(request, _)| request.request_id == request_id)
    }
}

static WAITING: LazyLock<Waiting> = LazyLock::new(Waiting::default);

/// `allow_workspace_code` from the local socket. Anything can connect to it,
/// including an agent in the untrusted workspace itself, so the user is asked
/// in the app. Returns whether the workspace was untrusted.
pub(crate) async fn ask(w: &Worker, workspace_id: &str) -> Result<bool, String> {
    ask_with(w, &WAITING, workspace_id, ANSWER_TIMEOUT).await
}

async fn ask_with(
    w: &Worker,
    waiting: &Waiting,
    workspace_id: &str,
    timeout: Duration,
) -> Result<bool, String> {
    let id = workspace_id.to_string();
    let workspace = with_db(w, move |db| {
        db.list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == id)
            .ok_or_else(|| "Workspace not found".to_string())
    })
    .await?;
    if workspace.code_trust.is_trusted() {
        return Ok(false);
    }
    let request = AllowRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        workspace_id: workspace_id.to_string(),
        workspace_name: workspace.name,
        // What the dialog shows, whatever the caller sent.
        head_sha: head(w, workspace_id).await?,
    };
    let request_id = request.request_id.clone();
    let answer = waiting
        .ask(request, timeout, |request| {
            emit(w, TrustUpdate::Requested(request.clone()));
            // Visible, but without taking the focus from what the user does.
            let ctx = w.emitter.context();
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        })
        .await?;
    emit(w, TrustUpdate::RequestClosed { request_id });
    match answer {
        Answer::Allowed { changed } => Ok(changed),
        Answer::Failed(error) => Err(error),
        Answer::Declined => Err("Declined in the Claudette app. The code stays off.".into()),
        Answer::TimedOut => Err("Nobody answered in the Claudette app. The code stays off.".into()),
    }
}

/// The user's answer to a request from the local socket. `false` when they
/// declined.
async fn answer(
    w: &Worker,
    waiting: &Waiting,
    request_id: &str,
    allowed: bool,
) -> Result<bool, String> {
    let (request, reply) = waiting
        .take(request_id)
        .ok_or("This request is no longer waiting for an answer")?;
    if !allowed {
        let _ = reply.send(Answer::Declined);
        return Ok(false);
    }
    let result = allow(w, &request.workspace_id, &request.head_sha).await;
    let _ = reply.send(match &result {
        Ok(changed) => Answer::Allowed { changed: *changed },
        Err(error) => Answer::Failed(error.clone()),
    });
    result
}

// ----- stopping what runs -----

/// Stops a workspace's agents and terminals before its code is replaced.
pub(super) struct WorkspaceSessions<'a>(pub &'a Worker);

#[async_trait::async_trait]
impl StopSessions for WorkspaceSessions<'_> {
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String> {
        let w = self.0;
        let id = workspace_id.to_string();
        let chats = with_db(w, move |db| {
            db.list_chat_sessions_for_workspace(&id, true)
                .map_err(|e| e.to_string())
        })
        .await?;
        let mut agents: Vec<u32> = {
            let sessions = w.runtime.sessions.lock().await;
            sessions
                .values()
                .filter(|live| live.workspace_id == workspace_id)
                .map(|live| live.session.pid())
                .collect()
        };
        if let Ok(running) = w.running.lock() {
            agents.extend(chats.iter().filter_map(|chat| running.get(&chat.id)));
        }
        let shells = crate::terminal::open_shells::close(workspace_id);
        let mut processes = w.runtime.take_survivors(workspace_id);
        processes.extend(agents.into_iter().map(ProcessId::of));
        processes.extend(shells.iter().filter_map(|shell| shell.process()));
        // What they started may have detached, so by tree. The conversations
        // can still be resumed.
        match super::agent_runtime::reap::end_trees(processes).await {
            Ok(()) => {
                super::lifecycle::stop_workspace_agents(w, workspace_id, EndReason::for_sleep)
                    .await;
                // One whose environment still resolves lets go by itself.
                for shell in shells.iter().filter(|shell| shell.process().is_some()) {
                    shell.gone();
                }
                Ok(())
            }
            // The agents stay on record, and alive if not everything they
            // started was found: the next try needs them to find it.
            Err(left) => {
                w.runtime.keep_survivors(workspace_id, left.processes);
                Err(left.reason)
            }
        }
    }
}

#[cfg(test)]
#[path = "code_trust_tests.rs"]
mod tests;
