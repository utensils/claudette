//! Language servers for the editor: completion, problems, navigation and the
//! rest of what the Language Server Protocol offers, from servers the user
//! already has.
//!
//! [`Handle`] is all the app talks to. Messages go in through one ordered
//! channel and never block; [`Update`]s come out through [`Host::emit`]. One
//! task per workspace, server and project folder ([`session`]) owns the
//! process and a copy of the open files, so a server can be stopped when it is
//! idle, or crash, and be started again without the editor noticing.
//!
//! A server runs the project's code, so none starts in an untrusted workspace
//! (see [`crate::code_trust`] and [`process::may_start`]).

pub mod client;
pub mod commit;
pub mod detect;
pub mod edits;
#[cfg(test)]
mod fake;
pub mod items;
pub mod process;
pub mod servers;
mod session;
mod slots;
pub mod snippet;
pub mod text;
pub mod types;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

pub use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc, oneshot};

pub use commit::{Change, NotWritten, Why, Written};
pub use detect::Override;
pub use edits::{ClosedEdit, Location, OpenEdit, Trouble, WorkspaceEdit};
pub use items::Items;
pub use process::stop_at;
pub use servers::{SERVERS, Server, by_id, for_path};
pub use text::{Pos, Span, Splice, TextEdit, next_version};
pub use types::{Action, Diagnostic, Features, Hover, Item, Severity, Signature};

use crate::env_provider::ResolvedEnv;
use session::{Session, ToSession};
use slots::Slots;

/// The most servers that run at once. A new one takes the place of the one
/// that was used the longest time ago, of those of workspaces that are not on
/// screen first. Together they may also hold only so much memory, see
/// [`slots`].
pub const MOST_SERVERS: usize = 4;

/// The user's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub enabled: bool,
    pub servers: HashMap<String, Override>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            servers: HashMap::new(),
        }
    }
}

/// What a session needs from the app.
pub trait Host: Send + Sync + 'static {
    /// The workspace's environment, with its env providers applied.
    fn env(&self, workspace: &str) -> BoxFuture<'static, ResolvedEnv>;
    fn emit(&self, update: Update);
}

/// A question about one open file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// `again`: the last answer was incomplete.
    Complete {
        at: Pos,
        trigger: Option<char>,
        again: bool,
    },
    /// Documentation and imports of an item of the last completion.
    Item {
        list: u64,
        index: usize,
    },
    Hover(Pos),
    Signature {
        at: Pos,
        trigger: Option<char>,
        open: bool,
    },
    Definition(Pos),
    References(Pos),
    PrepareRename(Pos),
    Rename {
        at: Pos,
        name: String,
    },
    Actions(Span),
    /// Carry out an action of the last list.
    Act {
        list: u64,
        index: usize,
    },
    /// The second half of an action whose edit was applied.
    Command {
        list: u64,
        index: usize,
    },
    Format {
        width: usize,
        spaces: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// The items, and whether typing on needs a new list.
    Items(Arc<Items>, bool),
    Item {
        index: usize,
        doc: String,
        extra: Vec<TextEdit>,
    },
    Hover(Option<Hover>),
    Signature(Option<Signature>),
    Definition(Vec<Location>),
    References(Vec<Location>),
    /// Where the name is, and what to put in the input.
    RenameAt(Option<Span>, Option<String>),
    Actions(Vec<Action>),
    /// Apply this. `then`: ask for the action's command afterwards.
    Edit {
        edit: WorkspaceEdit,
        then: Option<(u64, usize)>,
    },
    Format(Vec<TextEdit>),
    /// The edit is for files that have changed since.
    Outdated,
    /// Nothing came of it; the text says why when the server did.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Starting,
    Ready,
    /// Stopped to save memory. The next use starts it.
    Idle,
    NotFound,
    /// The workspace's code may not run.
    Untrusted,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub workspace: String,
    pub server: &'static str,
    /// The project folder.
    pub root: PathBuf,
    pub program: Option<PathBuf>,
    pub state: State,
    /// Empty unless ready.
    pub features: Arc<Features>,
    /// What it is busy with, such as `Indexing 40%`.
    pub busy: Option<String>,
    /// Something it wants the user to know.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Status(Box<Status>),
    /// This file belongs to the session with this project folder.
    Attached {
        workspace: String,
        path: String,
        root: PathBuf,
    },
    Diagnostics {
        workspace: String,
        path: String,
        /// The version of the text they are for.
        version: u64,
        list: Vec<Diagnostic>,
    },
    Answer {
        workspace: String,
        path: String,
        id: u64,
        answer: Answer,
    },
    /// A command asked for this edit. Say what became of it with
    /// [`Handle::applied`]: the server waits for that. It knows already when
    /// this is an `Err`.
    Edit {
        workspace: String,
        token: u64,
        edit: Result<WorkspaceEdit, Trouble>,
    },
    /// A command wants to show this web page.
    Browse(String),
    /// What became of [`Handle::write`]. The files that were changed, which
    /// [`Write::Back`] can take back.
    Written {
        workspace: String,
        id: u64,
        result: Result<Vec<Written>, NotWritten>,
    },
}

/// Work on files that no server has open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    /// All of these changes, or none. `tabs`: the files the editor has open.
    All {
        changes: Vec<Change>,
        tabs: Vec<String>,
    },
    /// Take back what was written, where nobody changed it since.
    Back(Vec<Written>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub workspace: String,
    pub worktree: PathBuf,
    pub path: String,
    pub text: String,
    pub version: u64,
    /// For a file outside the worktree: the open file that led to it.
    pub from: Option<String>,
}

enum Msg {
    Open(Open),
    Doc(String, String, ToSession),
    Close(String, String),
    Disk(String, Vec<String>),
    Shown(Option<String>),
    Write(String, PathBuf, u64, Write),
    Applied(String, u64, bool),
    Recheck(String),
    Restart(String, &'static str),
    Configure(Config),
    Stop(oneshot::Sender<()>),
}

/// The app's end. Cheap to clone; nothing here blocks.
#[derive(Clone)]
pub struct Handle {
    tx: mpsc::UnboundedSender<Msg>,
    owner: u64,
}

impl Handle {
    /// Must run inside a Tokio runtime.
    pub fn start(db: PathBuf, host: Arc<dyn Host>) -> Self {
        Self::with_limits(db, host, Limits::default())
    }

    fn with_limits(db: PathBuf, host: Arc<dyn Host>, limits: Limits) -> Self {
        Self::with(Shared::new(db, host, limits))
    }

    fn with(shared: Arc<Shared>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let owner = shared.owner;
        tokio::spawn(manage(rx, shared));
        Self { tx, owner }
    }

    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
    }

    fn doc(&self, workspace: &str, path: &str, m: ToSession) {
        self.send(Msg::Doc(workspace.into(), path.into(), m));
    }

    /// A file opened, or its text is new as a whole.
    pub fn open(&self, open: Open) {
        self.send(Msg::Open(open));
    }

    pub fn change(&self, workspace: &str, path: &str, splice: Splice, version: u64) {
        let path_ = path.to_owned();
        self.doc(workspace, path, ToSession::Change(path_, splice, version));
    }

    pub fn close(&self, workspace: &str, path: &str) {
        self.send(Msg::Close(workspace.into(), path.into()));
    }

    pub fn saved(&self, workspace: &str, path: &str) {
        self.doc(workspace, path, ToSession::Saved(path.into()));
    }

    /// The answer comes as [`Update::Answer`] with `id`. A newer question of
    /// the same kind cancels an older one.
    pub fn ask(&self, workspace: &str, path: &str, id: u64, ask: Ask) {
        self.doc(workspace, path, ToSession::Ask(path.into(), id, ask));
    }

    /// The user is working with this file: keep its server.
    pub fn touch(&self, workspace: &str, path: &str) {
        self.doc(workspace, path, ToSession::Touch);
    }

    /// Files that something else changed.
    pub fn changed_on_disk(&self, workspace: &str, paths: Vec<String>) {
        self.send(Msg::Disk(workspace.into(), paths));
    }

    /// The workspace on screen.
    pub fn shown(&self, workspace: Option<&str>) {
        self.send(Msg::Shown(workspace.map(str::to_owned)));
    }

    /// [`Update::Written`] with `id` says what became of it.
    pub fn write(&self, workspace: &str, worktree: &Path, id: u64, what: Write) {
        self.send(Msg::Write(workspace.into(), worktree.into(), id, what));
    }

    /// The end of an [`Update::Edit`]. Send the changes to open files first.
    pub fn applied(&self, workspace: &str, token: u64, applied: bool) {
        self.send(Msg::Applied(workspace.into(), token, applied));
    }

    /// The workspace's trust may have changed.
    pub fn recheck(&self, workspace: &str) {
        self.send(Msg::Recheck(workspace.into()));
    }

    pub fn restart(&self, workspace: &str, server: &'static str) {
        self.send(Msg::Restart(workspace.into(), server));
    }

    /// New settings. Every server stops; open the files again.
    pub fn configure(&self, config: Config) {
        self.send(Msg::Configure(config));
    }

    /// Stop everything. Returns when no server is left.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        self.send(Msg::Stop(tx));
        let _ = tokio::time::timeout(Duration::from_secs(2), rx).await;
        process::stop_all(self.owner);
    }
}

#[derive(Debug, Clone, Copy)]
struct Limits {
    servers: usize,
    /// Without use; and without open files, or while the user looks at another
    /// workspace. A server can hold gigabytes.
    idle: Duration,
    unused: Duration,
    /// The first pause before a crashed server starts again.
    backoff: Duration,
    /// How long a server may take to leave.
    leave: Duration,
    /// Bytes that all of them may hold together, with what they started.
    memory: u64,
    /// How often that is looked at.
    sample: Duration,
    measure: fn(&[u32]) -> Vec<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            servers: MOST_SERVERS,
            idle: Duration::from_secs(10 * 60),
            unused: Duration::from_secs(2 * 60),
            backoff: Duration::from_secs(1),
            leave: Duration::from_millis(1500),
            memory: slots::most_memory(),
            sample: Duration::from_secs(30),
            measure: crate::process_tree::memory::of_trees,
        }
    }
}

struct Shared {
    owner: u64,
    db: PathBuf,
    host: Arc<dyn Host>,
    limits: Limits,
    slots: Mutex<Slots>,
    freed: Notify,
}

impl Shared {
    fn new(db: PathBuf, host: Arc<dyn Host>, limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            owner: process::fresh(),
            db,
            host,
            limits,
            slots: Mutex::default(),
            freed: Notify::new(),
        })
    }
}

/// The worktree `path` is in, and where in it: that of another workspace when
/// it lies inside `tree`, or behind a link. Its code is that workspace's, so
/// its server is not the one of `tree`.
fn entered(db: &Path, tree: &Path, path: &str) -> (PathBuf, String) {
    let own = || (tree.to_owned(), path.to_owned());
    let folder = tree.join(path);
    let folder = folder.parent().and_then(|p| p.canonicalize().ok());
    let db = crate::db::Database::open(db).ok();
    let (Some(folder), Some(db)) = (folder, db) else {
        return own();
    };
    let workspace = crate::code_trust::entered_workspace(&db, &folder);
    let inner = workspace.ok().flatten().and_then(|w| w.worktree_path);
    let inner = inner.and_then(|p| Path::new(&p).canonicalize().ok());
    let (Some(inner), folder) = (inner.map(edits::simple), edits::simple(folder)) else {
        return own();
    };
    if inner == tree {
        return own();
    }
    let name = Path::new(path).file_name().map(Path::new);
    let rest = folder.strip_prefix(&inner).ok().zip(name);
    let rest = rest.map(|(folder, name)| folder.join(name).to_string_lossy().into_owned());
    rest.map_or_else(own, |rest| (inner, rest))
}

type Key = (String, &'static str, PathBuf);

struct Manager {
    shared: Arc<Shared>,
    config: Config,
    sessions: HashMap<Key, mpsc::UnboundedSender<ToSession>>,
    docs: HashMap<(String, String), Key>,
    next: u64,
}

impl Manager {
    async fn open(&mut self, open: Open) {
        let Some((server, language)) = for_path(&open.path) else {
            return;
        };
        let user = self.config.servers.get(server.id).cloned();
        let user = user.unwrap_or_default();
        if !self.config.enabled || !user.enabled {
            return;
        }
        let doc = (open.workspace.clone(), open.path.clone());
        // Outside the worktree: with the file that led there, if it speaks
        // the same language.
        let from = open.from.clone().and_then(|from| {
            let key = self.docs.get(&(open.workspace.clone(), from))?;
            (key.1 == server.id).then(|| key.clone())
        });
        let outside = Path::new(&open.path).is_absolute();
        let (tree, path) = (open.worktree.clone(), open.path.clone());
        let db = self.shared.db.clone();
        let place = tokio::task::spawn_blocking(move || {
            let tree = edits::simple(tree.canonicalize().ok()?);
            let (inner, path) = entered(&db, &tree, &path);
            let root = servers::project_root(server, &inner, &path);
            Some((tree, root))
        });
        let Some((worktree, root)) = place.await.ok().flatten() else {
            return;
        };
        let key = match from {
            Some(key) if outside => key,
            _ if outside => return,
            _ => (open.workspace.clone(), server.id, root),
        };
        if self.docs.get(&doc).is_some_and(|k| *k != key) {
            self.close(&doc);
        }
        if !self.sessions.contains_key(&key) {
            self.next += 1;
            let tx = Session::start(
                self.next,
                self.shared.clone(),
                server,
                user,
                open.workspace.clone(),
                worktree,
                key.2.clone(),
            );
            self.sessions.insert(key.clone(), tx);
        }
        self.shared.host.emit(Update::Attached {
            workspace: open.workspace,
            path: open.path.clone(),
            root: key.2.clone(),
        });
        self.docs.insert(doc.clone(), key);
        self.tell(
            &doc,
            ToSession::Open {
                path: open.path,
                language,
                text: open.text,
                version: open.version,
            },
        );
    }

    fn tell(&self, doc: &(String, String), m: ToSession) {
        let tx = self.docs.get(doc).and_then(|k| self.sessions.get(k));
        match (tx, m) {
            (Some(tx), m) => {
                let _ = tx.send(m);
            }
            // The editor waits for every answer.
            (None, ToSession::Ask(path, id, _)) => self.shared.host.emit(Update::Answer {
                workspace: doc.0.clone(),
                path,
                id,
                answer: Answer::Failed(String::new()),
            }),
            _ => {}
        }
    }

    fn close(&mut self, doc: &(String, String)) {
        self.tell(doc, ToSession::Close(doc.1.clone()));
        self.docs.remove(doc);
    }

    fn each(&self, workspace: &str, m: impl Fn() -> ToSession) {
        for (key, tx) in &self.sessions {
            if key.0 == workspace {
                let _ = tx.send(m());
            }
        }
    }

    /// End every session and wait until its process is gone.
    async fn stop(&mut self) {
        self.docs.clear();
        let mut left = Vec::new();
        for (_, tx) in self.sessions.drain() {
            let (done, wait) = oneshot::channel();
            if tx.send(ToSession::Stop(done)).is_ok() {
                left.push(wait);
            }
        }
        futures::future::join_all(left).await;
    }
}

async fn manage(mut rx: mpsc::UnboundedReceiver<Msg>, shared: Arc<Shared>) {
    let mut m = Manager {
        shared,
        config: Config::default(),
        sessions: HashMap::new(),
        docs: HashMap::new(),
        next: 0,
    };
    while let Some(msg) = rx.recv().await {
        match msg {
            Msg::Open(open) => m.open(open).await,
            Msg::Doc(workspace, path, msg) => m.tell(&(workspace, path), msg),
            Msg::Close(workspace, path) => m.close(&(workspace, path)),
            Msg::Disk(workspace, paths) => {
                m.each(&workspace, || ToSession::Disk(paths.clone()));
            }
            Msg::Shown(workspace) => {
                // With Settings open, the last one is still where the user is.
                if workspace.is_some() {
                    m.shared.show(workspace.clone());
                }
                for (key, tx) in &m.sessions {
                    let away = workspace.as_ref() != Some(&key.0);
                    let _ = tx.send(ToSession::Away(away));
                }
            }
            Msg::Applied(workspace, token, applied) => {
                m.each(&workspace, || ToSession::Applied(token, applied));
            }
            Msg::Write(workspace, worktree, id, what) => {
                // Which of them did change is found out where they are told.
                let paths: Vec<String> = match &what {
                    Write::All { changes, .. } => changes.iter().map(|c| c.path.clone()).collect(),
                    Write::Back(done) => done.iter().map(|w| w.path.clone()).collect(),
                };
                let result = tokio::task::spawn_blocking(move || match what {
                    Write::All { changes, tabs } => commit::commit(&worktree, &changes, &tabs),
                    Write::Back(done) => {
                        commit::undo(&worktree, &done)?;
                        Ok(Vec::new())
                    }
                });
                let result = result.await;
                let result =
                    result.unwrap_or_else(|e| Err(NotWritten::from(Why::Other(e.to_string()))));
                m.each(&workspace, || ToSession::Disk(paths.clone()));
                m.shared.host.emit(Update::Written {
                    workspace,
                    id,
                    result,
                });
            }
            Msg::Recheck(workspace) => m.each(&workspace, || ToSession::Recheck),
            Msg::Restart(workspace, server) => {
                for (key, tx) in &m.sessions {
                    if key.0 == workspace && key.1 == server {
                        let _ = tx.send(ToSession::Restart);
                    }
                }
            }
            Msg::Configure(config) => {
                if config != m.config {
                    m.config = config;
                    m.stop().await;
                }
            }
            Msg::Stop(done) => {
                m.stop().await;
                let _ = done.send(());
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
