//! One server for one project folder of one workspace: when it runs, what it
//! was told, and what it said.

use std::collections::HashMap;
use std::mem::{Discriminant, discriminant};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{AbortHandle, JoinSet};

use crate::code_trust::in_use::{InUse, in_use};

use super::client::{Client, Failure, Inbox, Incoming, Mail};
use super::detect::{Found, Search};
use super::edits::{self, Known, Location, Seen, Stamp, Target, Trouble, WorkspaceEdit};
use super::items::Items;
use super::process::{self, Process, Refused};
use super::servers::{self, Server};
use super::slots::Permit;
use super::text::{Encoding, Splice, Text};
use super::types::{self, Defaults, Features};
use super::{Answer, Ask, BoxFuture, Override, Shared, State, Status, Update};
use quest::{Actions, Command, Quest};

mod quest;

/// Some servers read the whole project before they say hello.
const HELLO: Duration = Duration::from_secs(120);
const ANSWER: Duration = Duration::from_secs(10);
/// Renames and references look at every file.
const LONG_ANSWER: Duration = Duration::from_secs(60);
/// Asked-for diagnostics wait for a pause in typing.
const PULL: Duration = Duration::from_millis(300);
/// Progress is shown at most this often.
const PROGRESS: Duration = Duration::from_millis(250);
/// Before a server that was not found, or may not run, is tried again.
const RETRY: Duration = Duration::from_secs(20);
/// This many crashes and it stays down, unless it ran for [`HEALTHY`] before
/// one of them. A large project can take minutes to load, and a server that
/// runs out of memory crashes at the end of that.
const MOST_CRASHES: usize = 3;
const HEALTHY: Duration = Duration::from_secs(10 * 60);
const MOST_DIAGNOSTICS: usize = 1_000;
const MOST_PROGRESS: usize = 100;
/// More files than this are looked at beside the loop.
const FEW_FILES: usize = 64;

pub enum ToSession {
    Open {
        path: String,
        language: &'static str,
        text: String,
        version: u64,
    },
    Change(String, Splice, u64),
    Close(String),
    Saved(String),
    Ask(String, u64, Ask),
    Touch,
    Disk(Vec<String>),
    /// Whether the user looks at another workspace.
    Away(bool),
    /// Trust or the environment may be different now.
    Recheck,
    Restart,
    /// Another server needs the room.
    Rest,
    /// What became of [`Update::Edit`] with this token. Comes after the
    /// changes it made to open files.
    Applied(u64, bool),
    Stop(oneshot::Sender<()>),
}

struct Doc {
    language: &'static str,
    /// Shared with what works on an answer. Copied when it changes meanwhile.
    text: Arc<Text>,
    version: u64,
    /// What the server sent by itself, and what it answered when asked. As
    /// they came: a code action wants them back.
    pushed: Vec<Value>,
    pulled: Vec<Value>,
    pull_at: Option<Instant>,
}

impl Doc {
    fn known(&self) -> Known {
        Known {
            version: self.version,
            text: self.text.clone(),
            disk: None,
        }
    }

    fn diagnostics(&self) -> impl Iterator<Item = &Value> {
        self.pushed
            .iter()
            .chain(&self.pulled)
            .take(MOST_DIAGNOSTICS)
    }
}

struct Link {
    client: Client,
    process: Process,
    features: Arc<Features>,
    program: PathBuf,
    started: SystemTime,
}

enum Done {
    Started(Result<(Box<Link>, Value, Inbox), State>),
    Answer {
        id: u64,
        path: String,
        ask: Ask,
        reply: Result<Value, Failure>,
    },
    Located(u64, String, Ask, Vec<Location>),
    /// See [`quest`].
    Replied(u64, Result<Value, Failure>),
    Again(u64),
    /// The files a rename could be about, before it is asked for.
    Scanned(u64, Vec<(String, Option<Stamp>)>),
    Read(u64, Result<Vec<(String, Known)>, Trouble>),
    Edited(u64, Option<(u64, usize)>, Result<WorkspaceEdit, Trouble>),
    /// An edit the server wants by itself, as part of a command.
    Pushed(u64, Result<WorkspaceEdit, Trouble>),
    Pulled(String, u64, Result<Value, Failure>),
    Disk(Vec<(String, Option<Stamp>)>),
}

fn stamps(worktree: &Path, paths: Vec<String>) -> Vec<(String, Option<Stamp>)> {
    let one = |path: String| {
        let stamp = Stamp::of(&worktree.join(&path));
        (path, stamp)
    };
    paths.into_iter().map(one).collect()
}

pub struct Session {
    id: u64,
    shared: Arc<Shared>,
    tx: mpsc::UnboundedSender<ToSession>,
    server: &'static Server,
    user: Override,
    workspace: String,
    worktree: PathBuf,
    root: PathBuf,
    docs: HashMap<String, Doc>,
    encoding: Encoding,
    link: Option<Box<Link>>,
    incoming: Option<Inbox>,
    starting: bool,
    state: State,
    retry_at: Option<Instant>,
    crashes: usize,
    used: Instant,
    /// Its workspace is not on screen.
    away: bool,
    /// When the files changed that the server was told of, `None` for those
    /// that are gone. The others are as they were when it started.
    told: HashMap<String, Option<Stamp>>,
    /// The files it was told of last, and when.
    news: Vec<(String, Instant)>,
    jobs: JoinSet<Done>,
    asked: HashMap<Discriminant<Ask>, (AbortHandle, u64, String)>,
    /// The questions whose answers change files, and the files that only the
    /// server has open for them.
    quests: HashMap<u64, Quest>,
    lent: HashMap<String, Known>,
    /// The last completion and the last actions, for what follows them.
    items: (u64, Vec<Value>, Defaults),
    actions: Actions,
    command: Option<Command>,
    /// Its edits that wait for the editor, with the server's name for each.
    edits: HashMap<u64, Value>,
    /// Token and title of what it is working on, and how far it is.
    progress: Vec<(Value, String, String)>,
    note: Option<String>,
    progress_at: Option<Instant>,
    /// The program that was started last.
    tried: Arc<Mutex<Option<PathBuf>>>,
}

async fn next(rx: &mut Option<Inbox>) -> Option<Mail> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn ended(link: &mut Option<Box<Link>>) {
    match link {
        Some(link) => link.process.ended().await,
        None => std::future::pending().await,
    }
}

async fn at(when: Option<Instant>) {
    match when {
        Some(when) => tokio::time::sleep_until(when.into()).await,
        None => std::future::pending().await,
    }
}

/// Work beside the loop. Boxed, so that there is one kind of task.
fn job(jobs: &mut JoinSet<Done>, work: impl Future<Output = Done> + Send + 'static) -> AbortHandle {
    let work: BoxFuture<'static, Done> = Box::pin(work);
    jobs.spawn(work)
}

impl Session {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        id: u64,
        shared: Arc<Shared>,
        server: &'static Server,
        user: Override,
        workspace: String,
        worktree: PathBuf,
        root: PathBuf,
    ) -> mpsc::UnboundedSender<ToSession> {
        let (tx, rx) = mpsc::unbounded_channel();
        let session = Self {
            id,
            shared,
            tx: tx.clone(),
            server,
            user,
            workspace,
            worktree,
            root,
            docs: HashMap::new(),
            encoding: Encoding::default(),
            link: None,
            incoming: None,
            starting: false,
            state: State::Idle,
            retry_at: None,
            crashes: 0,
            used: Instant::now(),
            away: false,
            told: HashMap::new(),
            news: Vec::new(),
            quests: HashMap::new(),
            lent: HashMap::new(),
            jobs: JoinSet::new(),
            asked: HashMap::new(),
            items: Default::default(),
            actions: Default::default(),
            command: None,
            edits: HashMap::new(),
            progress: Vec::new(),
            note: None,
            progress_at: None,
            tried: Default::default(),
        };
        tokio::spawn(session.run(rx));
        tx
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<ToSession>) {
        loop {
            let wake = self.wake();
            tokio::select! {
                // What the editor sends first: answers are about its text.
                biased;
                m = rx.recv() => match m {
                    Some(ToSession::Stop(done)) => {
                        self.rest(State::Idle).await;
                        let _ = done.send(());
                        return;
                    }
                    Some(m) => self.message(m).await,
                    None => return self.rest(State::Idle).await,
                },
                mail = next(&mut self.incoming) => match mail {
                    Some(mail) => self.incoming(mail.what).await,
                    None => self.crashed().await,
                },
                () = ended(&mut self.link) => self.crashed().await,
                Some(done) = self.jobs.join_next(), if !self.jobs.is_empty() => {
                    if let Ok(done) = done {
                        self.done(done);
                    }
                }
                () = at(wake) => self.tick().await,
            }
        }
    }

    // ------------------------------------------------------------ the clock

    /// When it is not wanted any more, unless somebody uses it.
    fn idle_at(&self) -> Instant {
        let limits = &self.shared.limits;
        let limit = if self.docs.is_empty() || self.away {
            limits.unused
        } else {
            limits.idle
        };
        self.used + limit
    }

    fn wake(&self) -> Option<Instant> {
        let pulls = self.docs.values().filter_map(|d| d.pull_at).min();
        // Only a crashed server starts again by itself.
        let retry = self.retry_at.filter(|_| self.state == State::Starting);
        let idle = (self.link.is_some() || retry.is_some()).then(|| self.idle_at());
        [idle, pulls, retry, self.progress_at]
            .into_iter()
            .flatten()
            .min()
    }

    async fn tick(&mut self) {
        let now = Instant::now();
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        let again = self.state == State::Starting && self.retry_at.is_some();
        if (self.link.is_some() || again) && self.idle_at() <= now {
            return self.rest(State::Idle).await;
        }
        if again && due(self.retry_at) {
            self.retry_at = None;
            // Nobody used it: that it crashed does not keep it alive.
            self.start_up();
        }
        if due(self.progress_at) {
            self.progress_at = None;
            self.report();
        }
        let pulls = self.docs.iter_mut().filter(|(_, d)| due(d.pull_at));
        let pulls: Vec<(String, u64)> = pulls
            .map(|(path, d)| {
                d.pull_at = None;
                (path.clone(), d.version)
            })
            .collect();
        for (path, version) in pulls {
            if let Some(link) = &self.link {
                let file = json!({ "uri": edits::uri(&self.worktree, &path) });
                let params = json!({ "textDocument": file });
                let request = link.client.request("textDocument/diagnostic", params);
                job(&mut self.jobs, async move {
                    Done::Pulled(path, version, request.within(LONG_ANSWER).await)
                });
            }
        }
    }

    // --------------------------------------------------------- start and stop

    /// The program that runs, or that did not start.
    fn program(&self) -> Option<PathBuf> {
        let tried = self.tried.lock().unwrap_or_else(|e| e.into_inner());
        let failed = matches!(self.state, State::Failed(_));
        let running = self.link.as_ref().map(|l| l.program.clone());
        running.or_else(|| tried.clone().filter(|_| failed))
    }

    fn report(&self) {
        let busy = self.progress.last().map(|(_, title, at)| {
            let text = format!("{title} {at}");
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        });
        let link = self.link.as_ref();
        self.shared.host.emit(Update::Status(Box::new(Status {
            workspace: self.workspace.clone(),
            server: self.server.id,
            root: self.root.clone(),
            program: self.program(),
            state: self.state.clone(),
            features: link.map(|l| l.features.clone()).unwrap_or_default(),
            busy,
            note: self.note.clone(),
        })));
    }

    fn enter(&mut self, state: State) {
        if self.state != state {
            self.state = state;
            self.report();
        }
    }

    /// Someone needs the server: start it unless it runs, or there is a
    /// reason not to.
    fn wanted(&mut self) {
        self.used = Instant::now();
        if self.link.is_some() {
            return self.shared.used(self.id);
        }
        self.start_up();
    }

    fn start_up(&mut self) {
        let waiting = self.retry_at.is_some_and(|at| at > Instant::now());
        let failed = matches!(self.state, State::Failed(_));
        if self.starting || waiting || failed || self.docs.is_empty() {
            return;
        }
        self.starting = true;
        self.retry_at = None;
        if !matches!(self.state, State::NotFound | State::Untrusted) {
            self.enter(State::Starting);
        }
        let shared = self.shared.clone();
        let (id, tx) = (self.id, self.tx.clone());
        let (server, user) = (self.server, self.user.clone());
        let (workspace, worktree, root) = (
            self.workspace.clone(),
            self.worktree.clone(),
            self.root.clone(),
        );
        let tried = self.tried.clone();
        job(&mut self.jobs, async move {
            let started = async {
                let place = (worktree.as_path(), root.as_path());
                let gate = |env: Option<&_>| {
                    process::may_start(&shared.db, &workspace, place, env).map_err(state_of)
                };
                // From before the trust is read until the server has ended.
                let mut held = Vec::new();
                for tree in process::worktrees(&shared.db, place) {
                    let held_one = in_use(&shared.db, &tree).await;
                    held.push(Arc::new(held_one.map_err(|_| State::Idle)?));
                }
                // The gates only read. This puts a lost marker back.
                crate::code_trust::for_workspace_at(&shared.db, &workspace);
                // Not even the environment of an untrusted workspace is made.
                gate(None)?;
                let env = shared.host.env(&workspace).await;
                let search = Search {
                    path: process::path_of(&env),
                    worktree: &worktree,
                    root: &root,
                    trusted: true,
                };
                gate(Some(&env))?;
                let found = search.server(server, &user).ok_or(State::NotFound)?;
                *tried.lock().unwrap_or_else(|e| e.into_inner()) = Some(found.program.clone());
                let permit = shared.take(id, &workspace, &tx).await;
                let held = (held, permit);
                launch(&shared, server, found, env, held, (&workspace, place)).await
            };
            Done::Started(started.await)
        });
    }

    fn started(&mut self, link: Box<Link>, hello: Value, incoming: Inbox) {
        let caps = hello.get("capabilities").unwrap_or(&Value::Null);
        let encoding = caps.get("positionEncoding").and_then(Value::as_str);
        self.encoding = Encoding::from_name(encoding);
        link.client.notify("initialized", json!({}));
        self.link = Some(link);
        self.incoming = Some(incoming);
        self.note = None;
        self.told.clear();
        self.news.clear();
        if self.crashes == 0 {
            // Loading took its time.
            self.used = Instant::now();
        }
        let paths: Vec<String> = self.docs.keys().cloned().collect();
        for path in paths {
            self.did_open(&path);
        }
        self.enter(State::Ready);
    }

    fn did_open(&mut self, path: &str) {
        let (Some(link), Some(doc)) = (&self.link, self.docs.get_mut(path)) else {
            return;
        };
        if doc.text.encoding != self.encoding {
            Arc::make_mut(&mut doc.text).encoding = self.encoding;
        }
        if !link.features.no_sync {
            let file = json!({
                "uri": edits::uri(&self.worktree, path),
                "languageId": doc.language,
                "version": doc.version,
                "text": doc.text.joined(),
            });
            link.client
                .notify("textDocument/didOpen", json!({ "textDocument": file }));
        }
        doc.pull_at = link.features.pull_diagnostics.then(Instant::now);
    }

    /// Forget what belonged to the process. Everyone who waits hears it.
    fn unlink(&mut self) -> Option<Box<Link>> {
        self.incoming = None;
        self.progress.clear();
        self.progress_at = None;
        self.command = None;
        self.edits.clear();
        self.quests.clear();
        self.lent.clear();
        for (_, (job, id, path)) in std::mem::take(&mut self.asked) {
            job.abort();
            self.answer(path, id, Answer::Failed(String::new()));
        }
        for doc in self.docs.values_mut() {
            doc.pull_at = None;
            doc.pushed.clear();
            doc.pulled.clear();
        }
        self.link.take()
    }

    /// Stop the server, politely.
    async fn rest(&mut self, state: State) {
        // A start that is under way ends with its job.
        if self.starting {
            self.starting = false;
            self.jobs.shutdown().await;
            self.jobs = JoinSet::new();
        }
        if let Some(link) = self.unlink() {
            let Link {
                client, process, ..
            } = *link;
            let limit = self.shared.limits.leave;
            let helpers = process.helpers().await;
            let bye = client.request("shutdown", Value::Null);
            let _ = bye.within(limit).await;
            client.notify("exit", Value::Null);
            process.leave(helpers, limit).await;
        }
        self.retry_at = None;
        self.crashes = 0;
        self.enter(state);
    }

    async fn crashed(&mut self) {
        // Its last words come through another pipe.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let Some(link) = self.unlink() else { return };
        let (was_ended, words) = (link.process.was_ended(), link.process.last_words());
        let ran = link.started.elapsed();
        // Its helpers can outlive it.
        link.process.leave(Vec::new(), Duration::ZERO).await;
        if was_ended {
            // Whoever ended it had a reason. The gate decides about the next,
            // but not while the reason is still being carried out.
            self.retry_at = Some(Instant::now() + RETRY);
            return self.enter(State::Idle);
        }
        tracing::warn!(
            target: "claudette::lsp",
            server = self.server.id,
            workspace = %self.workspace,
            "language server stopped by itself"
        );
        if ran.is_ok_and(|ran| ran > HEALTHY) {
            self.crashes = 0;
        }
        self.crashes += 1;
        if self.crashes >= MOST_CRASHES {
            return self.enter(State::Failed(words));
        }
        let pause = 4u32.pow(self.crashes as u32 - 1);
        self.retry_at = Some(Instant::now() + self.shared.limits.backoff * pause);
        self.enter(State::Starting);
    }

    // ------------------------------------------------------ from the editor

    async fn message(&mut self, m: ToSession) {
        match m {
            ToSession::Open {
                path,
                language,
                text,
                version,
            } => {
                self.did_close(&path);
                self.take_back(&path);
                let doc = Doc {
                    language,
                    text: Arc::new(Text::new(&text, self.encoding)),
                    version,
                    pushed: Vec::new(),
                    pulled: Vec::new(),
                    pull_at: None,
                };
                self.docs.insert(path.clone(), doc);
                self.did_open(&path);
                self.retry_at = self.retry_at.filter(|_| self.state == State::Starting);
                self.wanted();
                // This file's view has not heard it yet.
                self.report();
            }
            ToSession::Change(path, splice, version) => {
                self.changed(&path, splice, version);
                self.wanted();
            }
            ToSession::Close(path) => {
                self.did_close(&path);
                self.docs.remove(&path);
                // From now on the file counts, which the server reads itself.
                self.reads(path);
            }
            ToSession::Saved(path) => {
                let (Some(link), Some(doc)) = (&self.link, self.docs.get(&path)) else {
                    return;
                };
                if link.features.save {
                    let file = json!({ "uri": edits::uri(&self.worktree, &path) });
                    let mut params = json!({ "textDocument": file });
                    if link.features.save_text {
                        params["text"] = doc.text.joined().into();
                    }
                    link.client.notify("textDocument/didSave", params);
                }
                self.reads(path);
            }
            ToSession::Ask(path, id, ask) => self.ask(path, id, ask),
            ToSession::Touch => self.wanted(),
            ToSession::Disk(paths) => self.disk(paths),
            ToSession::Away(away) => {
                // It hears of every change. Only its own is one.
                if self.away != away {
                    self.away = away;
                    self.used = Instant::now();
                }
            }
            ToSession::Recheck => {
                self.retry_at = None;
                let shared = self.shared.clone();
                let workspace = self.workspace.clone();
                let (tree, root) = (self.worktree.clone(), self.root.clone());
                let gate = tokio::task::spawn_blocking(move || {
                    process::may_start(&shared.db, &workspace, (&tree, &root), None)
                });
                let gate = gate.await.unwrap_or(Err(Refused::Untrusted));
                match gate {
                    Ok(()) => {
                        if matches!(self.state, State::Failed(_)) {
                            self.enter(State::Idle);
                        }
                        self.wanted();
                    }
                    Err(refused) => self.rest(state_of(refused)).await,
                }
            }
            ToSession::Restart => {
                self.rest(State::Idle).await;
                self.wanted();
            }
            ToSession::Rest => self.rest(State::Idle).await,
            ToSession::Applied(token, applied) => self.applied(token, applied),
            ToSession::Stop(_) => {}
        }
    }

    /// The server knows this file as it is on disk now.
    fn reads(&mut self, path: String) {
        if self.link.is_some() {
            let stamp = Stamp::of(&self.worktree.join(&path));
            self.told.insert(path, stamp);
        }
    }

    /// Something may have changed these files. Not every server looks itself.
    fn disk(&mut self, paths: Vec<String>) {
        if self.link.is_none() {
            return;
        }
        if paths.len() <= FEW_FILES {
            let found = stamps(&self.worktree, paths);
            return self.tell(found);
        }
        let tree = self.worktree.clone();
        job(&mut self.jobs, async move {
            let found = tokio::task::spawn_blocking(move || stamps(&tree, paths));
            Done::Disk(found.await.unwrap_or_default())
        });
    }

    fn tell(&mut self, found: Vec<(String, Option<Stamp>)>) {
        // The text that was lent is not the file's any more.
        for (path, stamp) in &found {
            if self.lent.get(path).is_some_and(|k| !k.is_still(*stamp)) {
                self.take_back(path);
            }
        }
        let Some(link) = &self.link else { return };
        let mut changes = Vec::new();
        for (path, stamp) in found {
            let before = self.told.get(&path).copied();
            let same = match before {
                Some(before) => before == stamp,
                None => stamp.is_some_and(|s| s.changed <= link.started),
            };
            if same {
                continue;
            }
            let new = |s: Stamp| s.made.is_some_and(|at| at > link.started);
            // Created, changed, deleted.
            let kind = match stamp {
                None => 3,
                Some(stamp) if before.flatten().is_none() && new(stamp) => 1,
                Some(_) => 2,
            };
            changes.push(json!({ "uri": edits::uri(&self.worktree, &path), "type": kind }));
            if kind < 3 {
                self.news.retain(|n| n.0 != path);
                self.news.push((path.clone(), Instant::now()));
            }
            self.told.insert(path, stamp);
        }
        let old = self.news.len().saturating_sub(1_000);
        self.news.drain(..old);
        if !changes.is_empty() {
            link.client.notify(
                "workspace/didChangeWatchedFiles",
                json!({ "changes": changes }),
            );
        }
    }

    fn changed(&mut self, path: &str, splice: Splice, version: u64) {
        let Some(doc) = self.docs.get_mut(path) else {
            return;
        };
        let change = Arc::make_mut(&mut doc.text).splice(splice);
        doc.version = version;
        let Some(link) = self.link.as_ref().filter(|l| !l.features.no_sync) else {
            return;
        };
        let change = if link.features.full_sync {
            json!({ "text": doc.text.joined() })
        } else {
            change
        };
        let file = json!({ "uri": edits::uri(&self.worktree, path), "version": version });
        link.client.notify(
            "textDocument/didChange",
            json!({ "textDocument": file, "contentChanges": [change] }),
        );
        if link.features.pull_diagnostics {
            doc.pull_at = Some(Instant::now() + PULL);
        }
    }

    fn did_close(&mut self, path: &str) {
        if let Some(link) = self.link.as_ref().filter(|l| !l.features.no_sync)
            && self.docs.contains_key(path)
        {
            let file = json!({ "uri": edits::uri(&self.worktree, path) });
            link.client
                .notify("textDocument/didClose", json!({ "textDocument": file }));
        }
    }

    fn answer(&self, path: String, id: u64, answer: Answer) {
        self.shared.host.emit(Update::Answer {
            workspace: self.workspace.clone(),
            path,
            id,
            answer,
        });
    }

    fn ask(&mut self, path: String, id: u64, ask: Ask) {
        self.wanted();
        if let Some((old, id, _)) = self.asked.remove(&discriminant(&ask)) {
            old.abort();
            self.quests.remove(&id);
        }
        if matches!(ask, Ask::Command { .. }) {
            // The one before was withdrawn.
            self.command = None;
        }
        let changes = matches!(
            ask,
            Ask::Rename { .. } | Ask::Act { .. } | Ask::Command { .. }
        );
        if changes {
            self.quest(path, id, ask);
            return self.give_back();
        }
        let Some((method, params)) = self.question(&path, &ask) else {
            return self.answer(path, id, Answer::Failed(String::new()));
        };
        if matches!(ask, Ask::Actions(_)) {
            self.actions = Actions {
                params: params.clone(),
                version: self.docs.get(&path).map_or(0, |d| d.version),
                seen: self.seen(),
                ..Actions::default()
            };
        }
        let Some(link) = &self.link else { return };
        let limit = match ask {
            Ask::References(_) => LONG_ANSWER,
            _ => ANSWER,
        };
        let kind = discriminant(&ask);
        // Now, not in the job: what is typed next must not overtake it.
        let request = link.client.request(method, params);
        let file = path.clone();
        let job = job(&mut self.jobs, async move {
            let reply = request.within(limit).await;
            Done::Answer {
                id,
                path,
                ask,
                reply,
            }
        });
        self.asked.insert(kind, (job, id, file));
    }

    /// The action to carry out, when there is nothing left to ask about it.
    fn settled(&self, ask: &Ask) -> Option<Value> {
        let Ask::Act { list, index } = *ask else {
            return None;
        };
        let resolves = self.link.as_ref()?.features.action_resolve;
        let action = self.actions.raw.get(index)?;
        let whole = action.get("edit").is_some() || !resolves;
        (self.actions.id == list && whole).then(|| action.clone())
    }

    /// The request for `ask`, if the server runs and offers it.
    fn question(&mut self, path: &str, ask: &Ask) -> Option<(&'static str, Value)> {
        let features = self.link.as_ref()?.features.clone();
        let doc = self.docs.get(path)?;
        let file = json!({ "uri": edits::uri(&self.worktree, path) });
        let here =
            |at: super::Pos| json!({ "textDocument": file, "position": doc.text.position(at) });
        Some(match ask {
            Ask::Complete { at, trigger, again } if features.completion => {
                let mut params = here(*at);
                // 1: by typing or by hand, 2: a character, 3: more of the last.
                params["context"] =
                    match trigger.filter(|c| features.completion_triggers.contains(c)) {
                        Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c }),
                        None => json!({ "triggerKind": if *again { 3 } else { 1 } }),
                    };
                ("textDocument/completion", params)
            }
            Ask::Item { list, index } if features.completion_resolve && self.items.0 == *list => {
                let item = self.items.1.get(*index)?;
                ("completionItem/resolve", self.items.2.whole(item))
            }
            Ask::Hover(at) if features.hover => ("textDocument/hover", here(*at)),
            Ask::Signature { at, trigger, open } if features.signature => {
                let mut params = here(*at);
                params["context"] = match trigger {
                    Some(c) => json!({
                        "triggerKind": 2, "triggerCharacter": c, "isRetrigger": open,
                    }),
                    None => {
                        json!({ "triggerKind": if *open { 3 } else { 1 }, "isRetrigger": open })
                    }
                };
                ("textDocument/signatureHelp", params)
            }
            Ask::Definition(at) if features.definition => ("textDocument/definition", here(*at)),
            Ask::References(at) if features.references => {
                let mut params = here(*at);
                params["context"] = json!({ "includeDeclaration": true });
                ("textDocument/references", params)
            }
            Ask::PrepareRename(at) if features.prepare_rename => {
                ("textDocument/prepareRename", here(*at))
            }
            Ask::Rename { at, name } if features.rename => {
                let mut params = here(*at);
                params["newName"] = name.as_str().into();
                ("textDocument/rename", params)
            }
            Ask::Actions(span) if features.actions => {
                let touches = |d: &&Value| {
                    let range = d.get("range").and_then(|r| doc.text.span(r));
                    range.is_some_and(|(a, b)| a <= span.1 && span.0 <= b)
                };
                let near: Vec<&Value> = doc.diagnostics().filter(touches).collect();
                let params = json!({
                    "textDocument": file,
                    "range": doc.text.range(*span),
                    "context": { "diagnostics": near, "triggerKind": 1 },
                });
                ("textDocument/codeAction", params)
            }
            Ask::Act { list, index } if self.actions.id == *list => {
                ("codeAction/resolve", self.actions.raw.get(*index)?.clone())
            }
            Ask::Command { list, index } if self.actions.id == *list => {
                let (command, arguments) = types::command(self.actions.raw.get(*index)?)?;
                let params = json!({ "command": command, "arguments": arguments });
                ("workspace/executeCommand", params)
            }
            Ask::Format { width, spaces } if features.format => (
                "textDocument/formatting",
                json!({
                    "textDocument": file,
                    "options": { "tabSize": width, "insertSpaces": spaces },
                }),
            ),
            _ => return None,
        })
    }

    /// The open files, for an answer that speaks of several.
    fn open_files(&self) -> edits::Open {
        let one = |(path, d): (&String, &Doc)| (path.clone(), d.known());
        self.docs.iter().map(one).collect()
    }

    // ------------------------------------------------------ from the server

    fn done(&mut self, done: Done) {
        match done {
            Done::Started(Ok((link, hello, incoming))) => {
                self.starting = false;
                self.started(link, hello, incoming);
            }
            Done::Started(Err(state)) => {
                self.starting = false;
                if matches!(state, State::NotFound | State::Untrusted | State::Idle) {
                    self.retry_at = Some(Instant::now() + RETRY);
                }
                self.enter(state);
            }
            Done::Answer {
                id,
                path,
                ask,
                reply,
            } => {
                let kind = discriminant(&ask);
                if self.asked.get(&kind).is_some_and(|a| a.1 == id) {
                    self.asked.remove(&kind);
                }
                match reply {
                    Ok(v) => self.answered(id, path, ask, v),
                    Err(Failure::Said(code, why)) if !overtaken(code) => {
                        self.answer(path, id, Answer::Failed(why));
                    }
                    Err(_) => self.answer(path, id, Answer::Failed(String::new())),
                }
            }
            Done::Replied(id, reply) => self.replied(id, reply),
            Done::Again(id) => self.send(id),
            Done::Scanned(id, found) => self.scanned(id, found),
            Done::Read(id, files) => self.read(id, files),
            Done::Edited(id, then, edit) => self.edited(id, then, edit),
            Done::Located(id, path, ask, places) => {
                let answer = match ask {
                    Ask::References(_) => Answer::References(places),
                    _ => Answer::Definition(places),
                };
                self.answer(path, id, answer);
            }
            Done::Disk(found) => self.tell(found),
            Done::Pushed(token, edit) => {
                match &edit {
                    Ok(edit) if edit.is_empty() => return self.applied(token, true),
                    Ok(_) => {}
                    Err(_) => self.applied(token, false),
                }
                // The user hears of it either way.
                self.shared.host.emit(Update::Edit {
                    workspace: self.workspace.clone(),
                    token,
                    edit,
                });
            }
            Done::Pulled(path, version, reply) => {
                let Some(doc) = self.docs.get_mut(&path) else {
                    return;
                };
                match reply {
                    // A newer text has its own question.
                    _ if doc.version != version => {}
                    Ok(mut v) => {
                        if let Some(Value::Array(mut list)) = v.get_mut("items").map(Value::take) {
                            list.truncate(MOST_DIAGNOSTICS);
                            doc.pulled = list;
                            self.diagnostics(&path);
                        }
                    }
                    Err(Failure::Said(code, _)) if overtaken(code) => {
                        doc.pull_at = Some(Instant::now() + PULL);
                    }
                    Err(_) => {}
                }
            }
        }
    }

    fn answered(&mut self, id: u64, path: String, ask: Ask, v: Value) {
        let Some(doc) = self.docs.get(&path) else {
            return self.answer(path, id, Answer::Failed(String::new()));
        };
        let text: &Text = &doc.text;
        let answer = match &ask {
            Ask::Complete { .. } => {
                let (mut raw, defaults, more) = types::raw_items(v);
                raw.retain(|v| v.get("label").is_some_and(Value::is_string));
                let items = raw.iter().filter_map(|v| types::item(v, &defaults, text));
                let items = Items::new(items.collect());
                self.items = (id, raw, defaults);
                Answer::Items(Arc::new(items), more)
            }
            Ask::Item { index, .. } => Answer::Item {
                index: *index,
                doc: types::item_doc(&v),
                extra: types::extra(&v, text),
            },
            Ask::Hover(_) => Answer::Hover(types::hover(&v, text)),
            Ask::Signature { .. } => Answer::Signature(types::signature(&v)),
            Ask::PrepareRename(_) => match types::rename_target(&v, text) {
                Some((span, name)) => Answer::RenameAt(span, name),
                None => Answer::Failed(String::new()),
            },
            Ask::Actions(_) => {
                let commands = self.link.as_ref().map(|l| l.features.commands.clone());
                let (shown, raw) = types::actions(v, &commands.unwrap_or_default());
                (self.actions.id, self.actions.raw) = (id, raw);
                Answer::Actions(shown)
            }
            Ask::Format { .. } => {
                let edits = v.as_array().map_or(&[][..], Vec::as_slice).iter();
                Answer::Format(edits.filter_map(|e| text.edit(e)).collect())
            }
            Ask::Definition(_) | Ask::References(_) => {
                let (tree, encoding, open) =
                    (self.worktree.clone(), self.encoding, self.open_files());
                job(&mut self.jobs, async move {
                    let found = types::locations(&v);
                    let places = edits::locations(tree, encoding, open, found).await;
                    Done::Located(id, path, ask, places)
                });
                return;
            }
            // Those are [`quest`]s.
            Ask::Rename { .. } | Ask::Act { .. } | Ask::Command { .. } => return,
        };
        self.answer(path, id, answer);
    }

    fn diagnostics(&self, path: &str) {
        let Some(doc) = self.docs.get(path) else {
            return;
        };
        let read = |v: &Value| types::diagnostic(v, &doc.text);
        let mut list: Vec<_> = doc.diagnostics().filter_map(read).collect();
        super::text::sort(&mut list, |d| {
            let (a, b) = d.span;
            [a.line, a.col, b.line, b.col, d.severity as usize]
        });
        list.dedup();
        self.shared.host.emit(Update::Diagnostics {
            workspace: self.workspace.clone(),
            path: path.to_owned(),
            version: doc.version,
            list,
        });
    }

    async fn incoming(&mut self, i: Incoming) {
        match i {
            Incoming::Closed => self.crashed().await,
            Incoming::Notification { method, params } => self.notified(&method, params),
            Incoming::Request { id, method, params } => self.requested(id, &method, params),
        }
    }

    fn notified(&mut self, method: &str, mut params: Value) {
        let text = |v: &Value, key: &str| {
            let text = v.get(key).and_then(Value::as_str);
            text.unwrap_or_default().to_owned()
        };
        match method {
            "textDocument/publishDiagnostics" => {
                let path = edits::path_of(&self.worktree, &text(&params, "uri"));
                let Some(path) = path else { return };
                // They were made for a text that is gone: the next ones come.
                let version = params.get("version").and_then(Value::as_u64);
                let Some(doc) = self.docs.get_mut(&path) else {
                    return;
                };
                if version.is_some_and(|v| v != doc.version) {
                    return;
                }
                if let Some(Value::Array(mut list)) = params.get_mut("diagnostics").map(Value::take)
                {
                    list.truncate(MOST_DIAGNOSTICS);
                    doc.pushed = list;
                    self.diagnostics(&path);
                }
            }
            "$/progress" => {
                let token = params.get("token").cloned().unwrap_or_default();
                let value = params.get("value").unwrap_or(&Value::Null);
                let how = value.get("percentage").and_then(Value::as_u64);
                let how = match how {
                    Some(n) => format!("{n}%"),
                    None => text(value, "message").chars().take(60).collect(),
                };
                match value.get("kind").and_then(Value::as_str) {
                    Some("begin") if self.progress.len() < MOST_PROGRESS => {
                        self.progress.push((token, text(value, "title"), how));
                    }
                    Some("end") => self.progress.retain(|p| p.0 != token),
                    _ => {
                        if let Some(p) = self.progress.iter_mut().find(|p| p.0 == token) {
                            p.2 = how;
                        }
                    }
                }
                self.progress_at
                    .get_or_insert_with(|| Instant::now() + PROGRESS);
            }
            "experimental/serverStatus" => {
                let good = text(&params, "health") == "ok";
                let note = text(&params, "message");
                let note = (!good && !note.is_empty()).then_some(note);
                if self.note != note {
                    self.note = note;
                    self.report();
                }
            }
            _ => {}
        }
    }

    fn requested(&mut self, id: Value, method: &str, params: Value) {
        let Some(link) = &self.link else { return };
        let result = match method {
            "workspace/configuration" => {
                let items = params.get("items").and_then(Value::as_array);
                let answer = |i: &Value| {
                    let section = i.get("section").and_then(Value::as_str);
                    servers::configuration(self.server, &self.root, section.unwrap_or_default())
                };
                items.into_iter().flatten().map(answer).collect()
            }
            "workspace/workspaceFolders" => json!([folder(&self.root)]),
            "workspace/applyEdit" => {
                let edit = params.get("edit").cloned().unwrap_or_default();
                match self.apply(id.clone(), edit) {
                    // The server hears of it when it is done.
                    Ok(()) => return,
                    Err(why) => json!({ "applied": false, "failureReason": why }),
                }
            }
            "workspace/diagnostic/refresh" => {
                if link.features.pull_diagnostics {
                    for doc in self.docs.values_mut() {
                        doc.pull_at = Some(Instant::now() + PULL);
                    }
                }
                Value::Null
            }
            "window/showDocument" => {
                // A web page, and only as part of a command the user picked.
                let url = params.get("uri").and_then(Value::as_str);
                let web = |u: &&str| u.starts_with("https://") || u.starts_with("http://");
                let url = url.filter(web).filter(|_| self.command.is_some());
                if let Some(url) = url {
                    self.shared.host.emit(Update::Browse(url.to_owned()));
                }
                json!({ "success": url.is_some() })
            }
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest"
            | "workspace/codeLens/refresh"
            | "workspace/foldingRange/refresh"
            | "workspace/inlayHint/refresh"
            | "workspace/inlineValue/refresh"
            | "workspace/semanticTokens/refresh" => Value::Null,
            _ => return link.client.refuse(id, method),
        };
        if let Some(link) = &self.link {
            link.client.respond(id, result);
        }
    }
}

/// The text changed, or the question was withdrawn: no error to show.
fn overtaken(code: i64) -> bool {
    matches!(code, -32802..=-32800)
}

fn state_of(refused: Refused) -> State {
    match refused {
        Refused::Untrusted => State::Untrusted,
        Refused::Inactive => State::Idle,
        Refused::Spawn(why) => State::Failed(why),
    }
}

fn folder(root: &std::path::Path) -> Value {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned());
    let uri = url::Url::from_file_path(root).map(String::from);
    json!({ "uri": uri.unwrap_or_default(), "name": name })
}

/// Start the program and say hello.
async fn launch(
    shared: &Arc<Shared>,
    server: &'static Server,
    found: Found,
    env: crate::env_provider::ResolvedEnv,
    held: (Vec<Arc<InUse>>, Permit),
    (workspace, (worktree, root)): (&str, (&Path, &Path)),
) -> Result<(Box<Link>, Value, Inbox), State> {
    let (program, started) = (found.program.clone(), SystemTime::now());
    let (db, workspace) = (shared.db.clone(), workspace.to_owned());
    let (tree, dir, owner) = (worktree.to_owned(), root.to_owned(), shared.owner);
    // A thread can't be stopped. When nobody waits for this one any more, it
    // starts nothing.
    let waits = Arc::new(());
    let waited_for = Arc::downgrade(&waits);
    let spawned = tokio::task::spawn_blocking(move || {
        let place = (tree.as_path(), dir.as_path());
        Process::start(owner, &found, place, held, &env, || {
            waited_for.upgrade().ok_or(Refused::Inactive)?;
            process::may_start(&db, &workspace, place, Some(&env))
        })
    });
    let spawned = spawned.await.map_err(|e| State::Failed(e.to_string()))?;
    drop(waits);
    let (mut process, reader, writer) = spawned.map_err(state_of)?;
    let (client, mut incoming) = Client::start(reader, writer);
    let uri = folder(root);
    let hello = client.request(
        "initialize",
        json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "Claudette", "version": env!("CARGO_PKG_VERSION") },
            "rootPath": root,
            "rootUri": uri["uri"],
            "workspaceFolders": [uri],
            "initializationOptions": servers::options(server),
            "capabilities": types::client_capabilities(),
        }),
    );
    let hello = hello.within(HELLO);
    tokio::pin!(hello);
    let reply = loop {
        // A few servers ask for their settings before they answer.
        tokio::select! {
            reply = &mut hello => break reply,
            mail = incoming.recv() => match mail.map(|m| m.what) {
                Some(Incoming::Request { id, method, .. }) => client.refuse(id, &method),
                Some(Incoming::Closed) | None => break Err(Failure::Gone),
                Some(Incoming::Notification { .. }) => {}
            },
            () = process.ended() => break Err(Failure::Gone),
        }
    };
    match reply {
        Ok(hello) => {
            let caps = hello.get("capabilities").unwrap_or(&Value::Null);
            let link = Link {
                features: Arc::new(Features::read(caps)),
                client,
                process,
                program,
                started,
            };
            Ok((Box::new(link), hello, incoming))
        }
        Err(failure) => {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if process.was_ended() {
                return Err(State::Idle);
            }
            let words = match failure {
                Failure::Said(_, why) => why,
                Failure::Gone => process.last_words(),
            };
            Err(State::Failed(words))
        }
    }
}
