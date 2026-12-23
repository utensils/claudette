//! A worker over a throwaway database and a chat with an in-memory Claude
//! process, for tests of what happens around a live agent.

use std::path::Path;
use std::sync::Arc;

use claudette::agent::{AgentEvent, AgentSession, AgentSettings, PersistentSession};
use claudette::code_trust::in_use::{InUse, hold_until_exit, in_use_blocking};
use claudette::db::{Database, NewReviewLink};
use claudette::env_provider::ResolvedEnv;
use tokio::io::{AsyncBufReadExt, BufReader, DuplexStream};
use tokio::sync::mpsc::UnboundedSender;

use super::{Live, TurnOptions, Worker, env_drift, migration, progress, remote_control, signature};
use crate::backend::{Emitter, Event};
use crate::state::tests_support::{repository, workspace};

pub(in crate::backend) const PR_URL: &str = "https://github.com/o/r/pull/7";

pub(in crate::backend) struct Fixture {
    pub dir: tempfile::TempDir,
    pub w: Worker,
    pub events: std::sync::mpsc::Receiver<Event>,
}

/// What a test reads from and feeds to the process.
pub(in crate::backend) struct Process {
    pub stdin: BufReader<DuplexStream>,
    pub output: UnboundedSender<AgentEvent>,
    _shell_watch: tokio::sync::oneshot::Receiver<()>,
}

impl Process {
    /// The next line written to the process.
    pub async fn line(&mut self) -> serde_json::Value {
        let mut line = String::new();
        self.stdin.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

/// What the next turn starts its process with.
#[derive(Debug, PartialEq)]
pub(in crate::backend) struct Start {
    pub resume: Option<String>,
    pub turn_count: u32,
    pub prelude: Option<String>,
}

impl Fixture {
    /// Prepare the next turn of a chat as a send does, up to its process.
    pub async fn next_start(&self, ws: &str, chat: &str, options: &TurnOptions) -> Start {
        let mut ctx = super::prepare(&self.w, ws, chat, options, false, false)
            .await
            .unwrap();
        let owner = migration::Owner::new(ctx.backend.effective_harness(), false);
        let prelude = migration::prepare(&self.w, &mut ctx, chat, owner, false)
            .await
            .unwrap();
        Start {
            resume: ctx.saved_session_id,
            turn_count: ctx.turn_count,
            prelude,
        }
    }

    /// Repository `r` in the fixture's directory.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        let mut repo = repository("r");
        repo.path = dir.path().to_string_lossy().into_owned();
        Database::open(&db_path)
            .unwrap()
            .insert_repository(&repo)
            .unwrap();
        let (emitter, events) = Emitter::test_pair();
        let w = Worker {
            db_path,
            emitter,
            running: Default::default(),
            runtime: Default::default(),
        };
        Self { dir, w, events }
    }

    pub fn db(&self) -> Database {
        Database::open(&self.w.db_path).unwrap()
    }

    /// Add a workspace and return its chat session.
    pub fn workspace(&self, id: &str) -> String {
        let db = self.db();
        db.insert_workspace(&workspace(id)).unwrap();
        Self::session(&db, id)
    }

    /// Add a workspace made to review pull request 7.
    pub fn review_workspace(&self, id: &str) -> String {
        let db = self.db();
        let link = NewReviewLink {
            number: 7,
            url: PR_URL,
            title: "t",
            head_sha: "a",
        };
        db.insert_review_workspace(&workspace(id), link).unwrap();
        Self::session(&db, id)
    }

    fn session(db: &Database, id: &str) -> String {
        match db.default_session_id_for_workspace(id).unwrap() {
            Some(session) => session,
            None => db.create_chat_session(id).unwrap().id,
        }
    }

    fn in_use(&self, ws: &str) -> Arc<InUse> {
        let rows = self.db().list_workspaces().unwrap();
        let path = rows.into_iter().find(|w| w.id == ws).unwrap().worktree_path;
        let path = path.unwrap_or_default();
        Arc::new(in_use_blocking(&self.w.db_path, Path::new(&path)).unwrap())
    }

    /// Put a live agent at `level` in the chat. Closing it stops `pid`.
    pub async fn live(&self, ws: &str, chat: &str, level: &str, pid: u32) -> Process {
        let (session, stdin, output) = PersistentSession::new_in_memory_for_test(pid);
        let (shell_watch, watched) = tokio::sync::oneshot::channel();
        let options = TurnOptions::default();
        let live = Live {
            session: Arc::new(AgentSession::from_claude_code(session)),
            workspace_id: ws.to_string(),
            sig: signature(&AgentSettings::default(), &options, level),
            env: env_drift::Stamp::of(&ResolvedEnv::default()),
            session_id: "sid".into(),
            allowed_tools: claudette::permissions::tools_for_level(level),
            exited_plan: false,
            mcp_config_dirty: false,
            _bridge: None,
            generation: 1,
            progress: progress::Store::default(),
            _shell_watch: shell_watch,
            remote: remote_control::Bridge::new(None),
        };
        hold_until_exit(self.in_use(ws), pid);
        let mut sessions = self.w.runtime.sessions.lock().await;
        sessions.insert(chat.to_string(), live);
        Process {
            stdin: BufReader::new(stdin),
            output,
            _shell_watch: watched,
        }
    }
}
