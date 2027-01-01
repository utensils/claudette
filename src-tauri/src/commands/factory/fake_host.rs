//! An [`AgentHost`] and [`FactoryHost`] for tests: a real SQLite file, fake workspaces and
//! sessions written straight to it, and a call log instead of agents.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use futures::future::BoxFuture;

use claudette::db::Database;
use claudette::factory::workspace_hold::WorkspaceHold;
use claudette::model::{AgentStatus, Workspace, WorkspaceStatus};
use claudette::slash_commands::SlashCommand;

use crate::commands::workspace::OnRowCreated;

use super::{
    AgentHost, BackendCheck, CreatedWorkspace, FactoryHost, FactoryRuntime, Host, RestoreError,
    RestoredWorkspace, SendSpec, SessionLiveness, SessionLocks,
};

/// One thing the orchestrator asked the host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Call {
    CreateWorkspace {
        repo_id: String,
        name: String,
        base_branch_override: Option<String>,
    },
    RestoreWorkspace {
        workspace_id: String,
    },
    CreateSession {
        workspace_id: String,
        name: String,
    },
    Send {
        session: String,
        prompt: String,
        spec: SendSpec,
    },
    Stop {
        session: String,
    },
    ReleaseIdle {
        session: String,
    },
    Archive {
        session: String,
    },
    Steer {
        session: String,
        prompt: String,
    },
    RespondPrompt {
        session: String,
        request_id: String,
        reply: super::super::subagent_prompts::PromptReply,
    },
}

/// A step a test injects into a host operation (it runs before the
/// operation's own work).
pub(crate) type Hook = Arc<dyn Fn(Host) -> BoxFuture<'static, ()> + Send + Sync>;

pub(crate) struct FakeHost {
    db_path: PathBuf,
    /// A path no database can be opened at.
    bad_db_path: PathBuf,
    db_opens: std::sync::atomic::AtomicUsize,
    /// The `db_path` call (by count) that gets the bad path (one failure).
    fail_db_open_at: Mutex<Option<usize>>,
    runtime: FactoryRuntime,
    me: OnceLock<Weak<FakeHost>>,
    pub calls: Mutex<Vec<Call>>,
    pub updated: Mutex<Vec<String>>,
    /// High-signal owner notifications recorded during tests: `(factory_id, title, is_approval)`.
    pub owner_notifications: Mutex<Vec<(String, String, bool)>>,
    /// Escalated-prompt notifications recorded during tests: `(workspace_id, kind)`.
    pub escalation_notifications: Mutex<Vec<(String, String)>>,
    /// Sessions with a live agent entry.
    pub live: Mutex<HashMap<String, SessionLiveness>>,
    /// Operations that fail: "create_workspace", "create_session", "send", "stop".
    pub fail: Mutex<HashSet<&'static str>>,
    /// How long creating a workspace, or restoring one, takes.
    pub create_workspace_delay: Mutex<Duration>,
    /// With a worktree base set, restores run the app's own restore with
    /// real git; without, they only flip the row.
    pub worktree_base: Mutex<Option<PathBuf>>,
    /// How long a send takes, to widen race windows.
    pub send_delay: Mutex<Duration>,
    /// Runs whenever the orchestrator asks for the runtime, in the calling
    /// task. It does so right before it plans a run, among other places. The
    /// hook must not call `runtime()` itself.
    pub on_runtime: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub on_create_workspace: Mutex<Option<Hook>>,
    /// Runs once the workspace row exists, while its setup would run.
    pub on_workspace_setup: Mutex<Option<Hook>>,
    /// Runs at the start of every send, before the session goes live.
    pub on_send: Mutex<Option<Hook>>,
    /// How many sends a bot that edits files still refuses.
    pub busy_sends: Mutex<u32>,
    /// Workspaces where a bot edits files: every send there is refused.
    pub busy_workspaces: Mutex<HashSet<String>>,
    /// Runs when the orchestrator stops an agent, after the call is logged:
    /// stands in for the turn end the stop causes.
    pub on_stop: Mutex<Option<Hook>>,
    /// Runs at the start of every `live_sessions` read.
    pub on_live_sessions: Mutex<Option<Hook>>,
    /// Sends made while `orchestrator::by_the_owner()` was true.
    pub owner_sends: Mutex<usize>,
    pub skills: Mutex<Vec<SlashCommand>>,
    /// Backend ids that are not usable (a definite cause).
    pub unavailable: Mutex<HashSet<String>>,
    /// Backend ids whose check fails transiently.
    pub backend_errors: Mutex<HashSet<String>>,
    /// Backend ids whose sends fail (sign-in, quota).
    pub send_fails_for: Mutex<HashSet<String>>,
    /// Session creation fails for a tab whose name contains this.
    pub fail_session_named: Mutex<Option<String>>,
    /// Backend ids (`""` for an agent with none) whose harness cannot run
    /// slash commands, besides the built-in `codex` and `antigravity` ids.
    pub no_slash_commands: Mutex<HashSet<String>>,
    /// Command files: name to text.
    pub command_files: Mutex<HashMap<String, String>>,
    /// The head commit of every worktree; `None` asks real git.
    pub head: Mutex<Option<String>>,
    /// Pending interactive prompts per chat session, for testing `run_pending_requests` / `run_respond`.
    pub pending_prompts:
        Mutex<HashMap<String, Vec<super::super::subagent_prompts::SessionPendingPrompt>>>,
    /// Simulated currently focused chat session in the UI.
    pub focused_session: Mutex<Option<String>>,
}

impl FakeHost {
    pub fn new(db_path: &Path) -> Arc<Self> {
        Self::build(db_path, false)
    }

    pub fn new_auto(db_path: &Path) -> Arc<Self> {
        Self::build(db_path, true)
    }

    fn build(db_path: &Path, auto_advance: bool) -> Arc<Self> {
        let host = Arc::new(Self {
            db_path: db_path.to_path_buf(),
            bad_db_path: db_path.join("no-such-dir").join("claudette.db"),
            db_opens: Default::default(),
            fail_db_open_at: Mutex::default(),
            runtime: FactoryRuntime::new(Duration::from_millis(20)).with_auto_advance(auto_advance),
            me: OnceLock::new(),
            calls: Mutex::default(),
            updated: Mutex::default(),
            owner_notifications: Mutex::default(),
            escalation_notifications: Mutex::default(),
            live: Mutex::default(),
            fail: Mutex::default(),
            create_workspace_delay: Mutex::new(Duration::ZERO),
            worktree_base: Mutex::default(),
            send_delay: Mutex::new(Duration::ZERO),
            on_runtime: Mutex::default(),
            on_create_workspace: Mutex::default(),
            on_workspace_setup: Mutex::default(),
            on_send: Mutex::default(),
            busy_sends: Mutex::default(),
            busy_workspaces: Mutex::default(),
            on_stop: Mutex::default(),
            on_live_sessions: Mutex::default(),
            owner_sends: Mutex::default(),
            skills: Mutex::default(),
            unavailable: Mutex::default(),
            backend_errors: Mutex::default(),
            send_fails_for: Mutex::default(),
            no_slash_commands: Mutex::default(),
            command_files: Mutex::default(),
            fail_session_named: Mutex::default(),
            head: Mutex::default(),
            pending_prompts: Mutex::default(),
            focused_session: Mutex::default(),
        });
        let _ = host.me.set(Arc::downgrade(&host));
        host
    }

    pub fn host(self: &Arc<Self>) -> Host {
        self.clone()
    }

    fn me(&self) -> Host {
        self.me.get().and_then(Weak::upgrade).expect("host alive")
    }

    /// Make the `k`-th database open from now (1-based) fail, once.
    pub fn fail_db_open_in(&self, k: usize) {
        let now = self.db_opens.load(std::sync::atomic::Ordering::SeqCst);
        *self.fail_db_open_at.lock().unwrap() = Some(now + k);
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    pub fn sends(&self) -> Vec<(String, String, SendSpec)> {
        self.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::Send {
                    session,
                    prompt,
                    spec,
                } => Some((session, prompt, spec)),
                _ => None,
            })
            .collect()
    }

    pub fn count(&self, pred: impl Fn(&Call) -> bool) -> usize {
        self.calls().iter().filter(|c| pred(c)).count()
    }

    /// The session's turn ended: it stays live and is idle.
    pub fn set_idle(&self, session: &str) {
        self.live
            .lock()
            .unwrap()
            .insert(session.to_string(), SessionLiveness::default());
    }

    /// Whether a send into the session has gone through. [`Call::Send`] is
    /// logged before that: a [`Self::set_idle`] in between would be undone,
    /// and the turn never end.
    pub fn turn_started(&self, session: &str) -> bool {
        self.live.lock().unwrap().contains_key(session)
    }

    pub fn set_live(&self, session: &str, live: SessionLiveness) {
        self.live.lock().unwrap().insert(session.to_string(), live);
    }

    fn fails(&self, op: &str) -> bool {
        self.fail.lock().unwrap().contains(op)
    }
}

#[async_trait::async_trait]
impl AgentHost for FakeHost {
    fn db_path(&self) -> &Path {
        let n = self
            .db_opens
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if *self.fail_db_open_at.lock().unwrap() == Some(n) {
            return &self.bad_db_path;
        }
        &self.db_path
    }

    fn session_locks(&self) -> &SessionLocks {
        &self.runtime.sessions
    }

    async fn branch_shas(
        &self,
        worktree: &str,
        base_branch: &str,
    ) -> (Option<String>, Option<String>) {
        let head = self.head.lock().unwrap().clone();
        match head {
            Some(head) => (Some(head), None),
            None => {
                claudette::factory::review_rounds::resolve::branch_shas(worktree, base_branch).await
            }
        }
    }

    async fn create_session(&self, workspace_id: &str, name: &str) -> Result<String, String> {
        self.calls.lock().unwrap().push(Call::CreateSession {
            workspace_id: workspace_id.into(),
            name: name.into(),
        });
        if self.fails("create_session")
            || self
                .fail_session_named
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|n| name.contains(n))
        {
            return Err("no sessions today".into());
        }
        let db = Database::open(&self.db_path).map_err(|e| e.to_string())?;
        let session = db
            .create_chat_session(workspace_id)
            .map_err(|e| e.to_string())?;
        db.rename_chat_session(&session.id, name)
            .map_err(|e| e.to_string())?;
        Ok(session.id)
    }

    async fn send_prompt(
        &self,
        chat_session_id: &str,
        prompt: &str,
        spec: &SendSpec,
    ) -> Result<(), String> {
        if super::super::orchestrator::by_the_owner() {
            *self.owner_sends.lock().unwrap() += 1;
        }
        self.calls.lock().unwrap().push(Call::Send {
            session: chat_session_id.into(),
            prompt: prompt.into(),
            spec: spec.clone(),
        });
        let hook = self.on_send.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(self.me()).await;
        }
        let delay = *self.send_delay.lock().unwrap();
        tokio::time::sleep(delay).await;
        {
            let mut busy = self.busy_sends.lock().unwrap();
            let held = self.busy_workspaces.lock().unwrap();
            let workspace = Database::open(&self.db_path)
                .ok()
                .filter(|_| !held.is_empty())
                .and_then(|db| db.get_chat_session(chat_session_id).ok()?)
                .map(|chat| chat.workspace_id);
            if *busy > 0 || workspace.is_some_and(|ws| held.contains(&ws)) {
                *busy = busy.saturating_sub(1);
                return Err(format!(
                    "{} the bot \"Fixer\" is editing files",
                    claudette::workflow::workspace_turn::WORKSPACE_BUSY
                ));
            }
        }
        if self.fails("send")
            || spec
                .backend_id
                .as_ref()
                .is_some_and(|b| self.send_fails_for.lock().unwrap().contains(b))
        {
            return Err("backend unreachable".into());
        }
        // The turn is running now.
        self.set_live(
            chat_session_id,
            SessionLiveness {
                busy: true,
                ..Default::default()
            },
        );
        Ok(())
    }

    async fn stop_agent(&self, chat_session_id: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(Call::Stop {
            session: chat_session_id.into(),
        });
        let hook = self.on_stop.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(self.me()).await;
        }
        if self.fails("stop") {
            return Err("it still runs".into());
        }
        self.set_idle(chat_session_id);
        Ok(())
    }

    async fn stop_background(&self, chat_session_id: &str) -> Result<(), String> {
        if let Some(live) = self.live.lock().unwrap().get_mut(chat_session_id) {
            live.background = false;
        }
        Ok(())
    }

    async fn release_idle_session(&self, chat_session_id: &str) -> Result<(), String> {
        let mut live = self.live.lock().unwrap();
        let idle = live.get(chat_session_id).is_some_and(|l| l.idle());
        if idle {
            live.remove(chat_session_id);
            drop(live);
            self.calls.lock().unwrap().push(Call::ReleaseIdle {
                session: chat_session_id.into(),
            });
        }
        Ok(())
    }

    async fn archive_session(&self, chat_session_id: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(Call::Archive {
            session: chat_session_id.into(),
        });
        self.live.lock().unwrap().remove(chat_session_id);
        if let Ok(db) = Database::open(&self.db_path) {
            let _ = db.archive_chat_session_only(chat_session_id);
        }
        Ok(())
    }

    async fn live_sessions(&self) -> HashMap<String, SessionLiveness> {
        let hook = self.on_live_sessions.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(self.me()).await;
        }
        self.live.lock().unwrap().clone()
    }

    fn skills(&self, _repo_path: &Path) -> Vec<SlashCommand> {
        self.skills.lock().unwrap().clone()
    }

    async fn steer_prompt(&self, chat_session_id: &str, prompt: &str) -> Result<(), String> {
        let delay = *self.send_delay.lock().unwrap();
        tokio::time::sleep(delay).await;
        if !self
            .live
            .lock()
            .unwrap()
            .get(chat_session_id)
            .is_some_and(|s| s.steerable)
        {
            return Err("No running Claude turn to steer".into());
        }
        self.calls.lock().unwrap().push(Call::Steer {
            session: chat_session_id.into(),
            prompt: prompt.into(),
        });
        Ok(())
    }

    fn command_text(&self, _repo_path: &Path, name: &str) -> Option<String> {
        self.command_files
            .lock()
            .unwrap()
            .get(name.trim_start_matches('/'))
            .cloned()
    }

    async fn pending_requests(
        &self,
        chat_session_id: &str,
    ) -> Vec<super::super::subagent_prompts::SessionPendingPrompt> {
        self.pending_prompts
            .lock()
            .unwrap()
            .get(chat_session_id)
            .cloned()
            .unwrap_or_default()
    }

    async fn respond_to_request(
        &self,
        chat_session_id: &str,
        request_id: &str,
        reply: super::super::subagent_prompts::PromptReply,
    ) -> Result<usize, String> {
        let remaining = {
            let mut map = self.pending_prompts.lock().unwrap();
            let list = map
                .get_mut(chat_session_id)
                .ok_or_else(|| format!("no pending requests for session {chat_session_id}"))?;
            let pos = list
                .iter()
                .position(|p| p.request_id == request_id)
                .ok_or_else(|| format!("no pending request {request_id}"))?;
            list.remove(pos);
            list.len()
        };
        if remaining == 0
            && let Some(live) = self.live.lock().unwrap().get_mut(chat_session_id)
        {
            live.needs_attention = false;
        }
        self.calls.lock().unwrap().push(Call::RespondPrompt {
            session: chat_session_id.to_string(),
            request_id: request_id.to_string(),
            reply,
        });
        Ok(remaining)
    }

    async fn check_agent(&self, backend_id: Option<&str>, model: Option<&str>) -> BackendCheck {
        self.check_backend(&claudette::model::RecipeAgent {
            backend_id: backend_id.map(str::to_string),
            model: model.map(str::to_string),
            ..Default::default()
        })
        .await
    }
}

#[async_trait::async_trait]
impl FactoryHost for FakeHost {
    fn runtime(&self) -> &FactoryRuntime {
        let hook = self.on_runtime.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook();
        }
        &self.runtime
    }

    fn focused_session_id(&self) -> Option<String> {
        self.focused_session.lock().unwrap().clone()
    }

    async fn create_workspace(
        &self,
        hold: &WorkspaceHold,
        name: &str,
        base_branch_override: Option<&str>,
        on_row_created: &OnRowCreated<'_>,
    ) -> Result<CreatedWorkspace, String> {
        let repo_id = hold.repository_id();
        self.calls.lock().unwrap().push(Call::CreateWorkspace {
            repo_id: repo_id.into(),
            name: name.into(),
            base_branch_override: base_branch_override.map(str::to_string),
        });
        let hook = self.on_create_workspace.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(self.me()).await;
        }
        let delay = *self.create_workspace_delay.lock().unwrap();
        tokio::time::sleep(delay).await;
        if self.fails("create_workspace") {
            return Err("setup exploded".into());
        }
        let db = Database::open(&self.db_path).map_err(|e| e.to_string())?;
        let id = uuid::Uuid::new_v4().to_string();
        // The real allocator suffixes a taken name; so does the fake.
        let taken: HashSet<String> = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|w| w.name)
            .collect();
        let name = (1..)
            .map(|i| {
                if i == 1 {
                    name.to_string()
                } else {
                    format!("{name}-{i}")
                }
            })
            .find(|n| !taken.contains(n))
            .unwrap();
        let name = name.as_str();
        let ws = Workspace {
            id: id.clone(),
            repository_id: repo_id.into(),
            name: name.into(),
            branch_name: format!("factory/{name}"),
            worktree_path: Some(format!("/tmp/wt/{id}")),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        };
        db.insert_workspace(&ws).map_err(|e| e.to_string())?;
        let session = db
            .default_session_id_for_workspace(&id)
            .map_err(|e| e.to_string())?
            .ok_or("no default session")?;
        drop(db);
        on_row_created(&id);
        let hook = self.on_workspace_setup.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(self.me()).await;
        }
        Ok(CreatedWorkspace {
            workspace_id: id,
            default_session_id: session,
            worktree_path: ws.worktree_path.unwrap(),
            branch_name: ws.branch_name,
        })
    }

    async fn restore_workspace(
        &self,
        workspace_id: &str,
    ) -> Result<RestoredWorkspace, RestoreError> {
        let failed = |e: &dyn std::fmt::Display| RestoreError::Failed(e.to_string());
        self.calls.lock().unwrap().push(Call::RestoreWorkspace {
            workspace_id: workspace_id.into(),
        });
        let base = self.worktree_base.lock().unwrap().clone();
        if let Some(base) = base {
            return claudette::factory::worker_restore::restore_archived(
                &self.db_path,
                &claudette::ops::NoopHooks,
                &base,
                workspace_id,
            )
            .await;
        }
        let db = Database::open(&self.db_path).map_err(|e| failed(&e))?;
        if !db
            .try_claim_archived_for_restore(workspace_id)
            .map_err(|e| failed(&e))?
        {
            return Err(failed(&"its workspace is no longer archived"));
        }
        drop(db);
        let delay = *self.create_workspace_delay.lock().unwrap();
        tokio::time::sleep(delay).await;
        let db = Database::open(&self.db_path).map_err(|e| failed(&e))?;
        let path = format!("/tmp/wt/{workspace_id}");
        db.update_workspace_status(workspace_id, &WorkspaceStatus::Active, Some(&path))
            .map_err(|e| failed(&e))?;
        let ws = db
            .list_workspaces()
            .map_err(|e| failed(&e))?
            .into_iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| failed(&"no such workspace"))?;
        Ok(RestoredWorkspace {
            workspace_id: ws.id,
            worktree_path: path,
            branch_name: ws.branch_name,
            adopted: false,
        })
    }

    fn emit_factory_updated(&self, factory_id: &str) {
        self.updated.lock().unwrap().push(factory_id.to_string());
    }

    fn notify_owner_action(&self, factory_id: &str, action_title: &str, is_approval: bool) {
        self.owner_notifications.lock().unwrap().push((
            factory_id.to_string(),
            action_title.to_string(),
            is_approval,
        ));
    }

    fn notify_prompt_escalated(&self, workspace_id: &str, kind: &str) {
        self.escalation_notifications
            .lock()
            .unwrap()
            .push((workspace_id.to_string(), kind.to_string()));
    }

    async fn check_backend(&self, agent: &claudette::model::RecipeAgent) -> BackendCheck {
        let id = agent.backend_id.clone().unwrap_or_default();
        if self.unavailable.lock().unwrap().contains(&id) {
            BackendCheck::Unavailable(format!("Unknown backend `{id}`"))
        } else if self.backend_errors.lock().unwrap().contains(&id) {
            BackendCheck::Error(format!("model discovery for `{id}` timed out"))
        } else {
            BackendCheck::Usable
        }
    }

    fn lacks_slash_commands(&self, agent: &claudette::model::RecipeAgent) -> bool {
        let id = agent.backend_id.clone().unwrap_or_default();
        let builtin = matches!(id.as_str(), "codex" | "codex-subscription" | "antigravity");
        builtin || self.no_slash_commands.lock().unwrap().contains(&id)
    }

    // The built-in backends by label; an unset model is `<backend>-default`.
    fn agent_identity(
        &self,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Option<claudette::factory::session_identity::AgentIdentity> {
        let backend = backend_id.unwrap_or("anthropic");
        let label = match backend {
            "anthropic" => "Claude",
            "codex" => "Codex",
            "antigravity" => "Antigravity",
            "unresolvable" => return None,
            other => other,
        };
        Some(claudette::factory::session_identity::AgentIdentity {
            backend_id: backend.to_string(),
            label: label.to_string(),
            model: model.map_or_else(|| format!("{backend}-default"), str::to_string),
        })
    }
}
