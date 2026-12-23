//! Questions whose answers change files.
//!
//! Whatever a server says about a file it read from disk is worth nothing: we
//! can't know which text it means. So the first answer only tells which files
//! are to be changed. Those the editor doesn't have open are lent to the
//! server: read once, and opened there with exactly that text. Then it is asked
//! again, and what it says now is about texts we know, by their versions. The
//! files are closed again when nobody asks any more.

use std::collections::HashSet;

use super::*;

/// This often it may name new files before we give up.
const MOST_PASSES: u8 = 3;
/// This often it may say that it is not ready, and how long it gets first.
const MOST_TRIES: u8 = 4;
const PAUSE: Duration = Duration::from_millis(150);
/// Bytes of all files that are lent at a time.
const MOST_LENT: usize = 128 * 1024 * 1024;
/// A server can take this long to look at a file that it was told of. A
/// question asked before lends it the file, so that it is not left out.
const FRESH: Duration = Duration::from_secs(3);
const MOST_FRESH: usize = 200;
/// A rename does not wait longer for the list of files.
const SCAN: Duration = Duration::from_secs(3);
/// Edits a command may ask for before the first is done.
const MOST_EDITS: usize = 4;

const LIST: &str = "textDocument/codeAction";
const RESOLVE: &str = "codeAction/resolve";

pub struct Quest {
    path: String,
    ask: Ask,
    method: &'static str,
    params: Value,
    /// Of the text of `path` that `params` speak of.
    version: u64,
    seen: Seen,
    passes: u8,
    tries: u8,
}

/// The last list of actions: what was asked, about which texts, and the
/// answer.
#[derive(Default)]
pub struct Actions {
    pub id: u64,
    pub raw: Vec<Value>,
    pub params: Value,
    pub version: u64,
    pub seen: Seen,
}

/// The command the user picked, while the server carries it out. It may ask
/// for edits meanwhile.
pub struct Command {
    pub id: u64,
    /// One of its edits was passed on, so it can't start over.
    edited: bool,
    /// Files it wants to change that were not lent to it. It is carried out
    /// again with them.
    wants: Vec<String>,
}

/// Whether the server of this project answers for the file.
fn is_ours(server: &Server, root: &Path, worktree: &Path, path: &str) -> bool {
    servers::for_path(path).is_some_and(|(s, _)| s.id == server.id)
        && worktree.join(path).starts_with(root)
}

impl Session {
    /// The versions of all texts the server has open.
    pub(super) fn seen(&self) -> Seen {
        let open = self.docs.iter().map(|(path, d)| (path.clone(), d.version));
        let lent = self.lent.iter().map(|(path, k)| (path.clone(), k.version));
        open.chain(lent).collect()
    }

    fn known(&self, path: &str) -> Option<Known> {
        let doc = self.docs.get(path).map(Doc::known);
        doc.or_else(|| self.lent.get(path).cloned())
    }

    fn finish(&mut self, id: u64, answer: Answer) {
        if let Some(quest) = self.quests.remove(&id) {
            self.asked.remove(&discriminant(&quest.ask));
            if self.command.as_ref().is_some_and(|c| c.id == id) {
                self.command = None;
            }
            self.answer(quest.path, id, answer);
            self.give_back();
        }
    }

    fn give_up(&mut self, id: u64, trouble: Trouble) {
        let answer = match trouble {
            Trouble::Outdated => Answer::Outdated,
            Trouble::Other(why) => Answer::Failed(why),
        };
        self.finish(id, answer);
    }

    /// Take the lent files back once nobody needs them.
    pub(super) fn give_back(&mut self) {
        if !self.quests.is_empty() || self.lent.is_empty() {
            return;
        }
        let paths: Vec<String> = self.lent.keys().cloned().collect();
        for path in &paths {
            self.take_back(path);
        }
        // From now on what is on disk counts, which may have changed.
        self.disk(paths);
    }

    pub(super) fn take_back(&mut self, path: &str) {
        if self.lent.remove(path).is_some()
            && let Some(link) = &self.link
        {
            let file = json!({ "uri": edits::uri(&self.worktree, path) });
            let file = json!({ "textDocument": file });
            link.client.notify("textDocument/didClose", file);
        }
    }

    pub(super) fn quest(&mut self, path: String, id: u64, ask: Ask) {
        let action = self.settled(&ask);
        let question = match action {
            Some(_) => Some((RESOLVE, Value::Null)),
            None => self.question(&path, &ask),
        };
        let version = self.docs.get(&path).map(|d| d.version);
        let (Some((method, params)), Some(version)) = (question, version) else {
            return self.answer(path, id, Answer::Failed(String::new()));
        };
        let act = matches!(ask, Ask::Act { .. });
        if matches!(ask, Ask::Command { .. }) {
            self.command = Some(Command {
                id,
                edited: false,
                wants: Vec::new(),
            });
        }
        let quest = Quest {
            path,
            // An action is for the text its list was made for.
            version: if act { self.actions.version } else { version },
            seen: if act {
                self.actions.seen.clone()
            } else {
                Seen::new()
            },
            ask,
            method,
            params,
            passes: 0,
            tries: 0,
        };
        let whole = matches!(quest.ask, Ask::Rename { .. });
        self.quests.insert(id, quest);
        match action {
            Some(action) => self.acted(id, action),
            None if whole => self.scan(id),
            None => self.send(id),
        }
    }

    /// A rename leaves out a file that the server has not heard of, and says
    /// nothing. Agents and terminals make files at any time, and not every
    /// server looks at the disk itself. So look for what changed first.
    fn scan(&mut self, id: u64) {
        let tree = self.worktree.clone();
        let mut paths: HashSet<String> = self.told.keys().cloned().collect();
        paths.retain(|path| self.ours(path));
        let (server, root) = (self.server, self.root.clone());
        self.work(id, async move {
            let all = crate::snapshot::list_worktree_files(tree.to_str().unwrap_or_default());
            let all = tokio::time::timeout(SCAN, all).await;
            let all = all.ok().and_then(Result::ok).unwrap_or_default();
            let found = tokio::task::spawn_blocking(move || {
                let ours = all.into_iter().filter(|p| is_ours(server, &root, &tree, p));
                paths.extend(ours);
                stamps(&tree, paths.into_iter().collect())
            });
            Done::Scanned(id, found.await.unwrap_or_default())
        });
    }

    pub(super) fn scanned(&mut self, id: u64, found: Vec<(String, Option<Stamp>)>) {
        self.tell(found);
        let fresh = self.fresh();
        if fresh.is_empty() {
            self.send(id);
        } else {
            self.lend(id, fresh, false);
        }
    }

    fn ours(&self, path: &str) -> bool {
        is_ours(self.server, &self.root, &self.worktree, path)
    }

    /// Files of this server's language that it was told of a moment ago.
    fn fresh(&mut self) -> Vec<String> {
        self.news.retain(|n| n.1.elapsed() < FRESH);
        if self.link.as_ref().is_none_or(|l| l.features.no_sync) {
            return Vec::new();
        }
        let news = self.news.iter().rev().map(|n| &n.0);
        news.filter(|path| self.ours(path) && !self.docs.contains_key(*path))
            .take(MOST_FRESH)
            .cloned()
            .collect()
    }

    /// Work beside the loop for a question, which ends with it.
    fn work(&mut self, id: u64, work: impl Future<Output = Done> + Send + 'static) {
        if let Some(quest) = self.quests.get(&id) {
            let (kind, path) = (discriminant(&quest.ask), quest.path.clone());
            let job = job(&mut self.jobs, work);
            self.asked.insert(kind, (job, id, path));
        }
    }

    /// Ask, or ask again, if that still makes sense.
    pub(super) fn send(&mut self, id: u64) {
        let seen = self.seen();
        let Some(quest) = self.quests.get_mut(&id) else {
            return;
        };
        if seen.get(&quest.path) != Some(&quest.version) {
            return self.give_up(id, Trouble::Outdated);
        }
        // Whether a server makes the edits of an action when it lists it or
        // when it is asked for them is not known: they are for both.
        if quest.method != RESOLVE {
            quest.seen = seen;
        }
        let limit = if quest.method == LIST || quest.method == RESOLVE {
            ANSWER
        } else {
            LONG_ANSWER
        };
        let Some(link) = &self.link else {
            return self.finish(id, Answer::Failed(String::new()));
        };
        // Now, not in the job: what is typed next must not overtake it.
        let request = link.client.request(quest.method, quest.params.clone());
        self.work(
            id,
            async move { Done::Replied(id, request.within(limit).await) },
        );
    }

    /// Open these files in the server with the text they have on disk, then
    /// ask. `needed`: without them there is no asking.
    fn lend(&mut self, id: u64, paths: Vec<String>, needed: bool) {
        if self.link.as_ref().is_none_or(|l| l.features.no_sync) {
            let why = "The server can only change files that are open in the editor";
            return self.give_up(id, Trouble::Other(why.into()));
        }
        let (tree, encoding) = (self.worktree.clone(), self.encoding);
        let mut room = MOST_LENT.saturating_sub(self.lent.values().map(Known::size).sum());
        self.work(id, async move {
            let mut files = Vec::new();
            for path in paths {
                let known = Known::read(&tree, &path, encoding).await;
                match known {
                    Some(known) if known.size() <= room => {
                        room -= known.size();
                        files.push((path, known));
                    }
                    None if !needed => {}
                    _ => {
                        let why = format!("Could not read {path}");
                        return Done::Read(id, Err(Trouble::Other(why)));
                    }
                }
            }
            Done::Read(id, Ok(files))
        });
    }

    pub(super) fn read(&mut self, id: u64, files: Result<Vec<(String, Known)>, Trouble>) {
        if !self.quests.contains_key(&id) {
            return;
        }
        let files = match files {
            Ok(files) => files,
            Err(trouble) => return self.give_up(id, trouble),
        };
        for (path, known) in files {
            // The user may have opened it meanwhile.
            if self.docs.contains_key(&path) || self.lent.contains_key(&path) {
                continue;
            }
            if let Some(link) = &self.link {
                let language = servers::for_path(&path).map_or("plaintext", |(_, id)| id);
                let file = json!({
                    "uri": edits::uri(&self.worktree, &path),
                    "languageId": language,
                    "version": known.version,
                    "text": known.text.joined(),
                });
                let file = json!({ "textDocument": file });
                link.client.notify("textDocument/didOpen", file);
                self.lent.insert(path, known);
            }
        }
        self.send(id);
    }

    pub(super) fn replied(&mut self, id: u64, reply: Result<Value, Failure>) {
        let Some(quest) = self.quests.get_mut(&id) else {
            return;
        };
        if let Some(command) = self.command.as_mut().filter(|c| c.id == id) {
            let wants = std::mem::take(&mut command.wants);
            if !wants.is_empty() {
                // Nothing came of it. Now with the files it needs.
                return self.lend(id, wants, true);
            }
        }
        match reply {
            Ok(v) => self.said(id, v),
            Err(Failure::Said(code, _)) if overtaken(code) && quest.tries < MOST_TRIES => {
                let pause = PAUSE * (1 << quest.tries);
                quest.tries += 1;
                self.work(id, async move {
                    tokio::time::sleep(pause).await;
                    Done::Again(id)
                });
            }
            Err(Failure::Said(code, why)) if !overtaken(code) => {
                self.finish(id, Answer::Failed(why));
            }
            Err(_) => self.finish(id, Answer::Failed(String::new())),
        }
    }

    fn said(&mut self, id: u64, v: Value) {
        let Some(quest) = self.quests.get_mut(&id) else {
            return;
        };
        match quest.ask {
            Ask::Act { list, index } if quest.method == LIST => {
                // The same action of the new list.
                let old = self
                    .actions
                    .raw
                    .get(index)
                    .filter(|_| self.actions.id == list);
                let same = |a: &&Value, key: &str| old.is_some_and(|o| o.get(key) == a.get(key));
                let all = v.as_array().into_iter().flatten();
                let mut all = all.filter(|a| same(a, "title") && same(a, "kind"));
                let action = all.next().cloned();
                let Some(action) = action.filter(|_| all.next().is_none()) else {
                    return self.give_up(id, Trouble::Outdated);
                };
                let resolves = self
                    .link
                    .as_ref()
                    .is_some_and(|l| l.features.action_resolve);
                if action.get("edit").is_some() || !resolves {
                    return self.acted(id, action);
                }
                (quest.method, quest.params) = (RESOLVE, action);
                self.send(id);
            }
            Ask::Act { .. } => self.acted(id, v),
            Ask::Command { .. } => {
                let edit = WorkspaceEdit::default();
                self.finish(id, Answer::Edit { edit, then: None });
            }
            _ => self.change(id, v, None),
        }
    }

    fn acted(&mut self, id: u64, action: Value) {
        let Some(Ask::Act { list, index }) = self.quests.get(&id).map(|q| q.ask.clone()) else {
            return;
        };
        if self.actions.id != list {
            return self.give_up(id, Trouble::Outdated);
        }
        let then = types::command(&action).map(|_| (list, index));
        let edit = action.get("edit").cloned().unwrap_or(json!({}));
        // The resolved action can bring its command along.
        if let Some(slot) = self.actions.raw.get_mut(index) {
            *slot = action;
        }
        self.change(id, edit, then);
    }

    /// The answer is this edit, if it is for texts we know. Otherwise they are
    /// lent, and the question is asked again.
    fn change(&mut self, id: u64, edit: Value, then: Option<(u64, usize)>) {
        let targets = match edits::targets(&self.worktree, &edit) {
            Ok(targets) => targets,
            Err(trouble) => return self.give_up(id, trouble),
        };
        let current = self.current(id);
        let Some(quest) = self.quests.get_mut(&id).filter(|_| current) else {
            return self.give_up(id, Trouble::Outdated);
        };
        let open = |path: &String| self.docs.contains_key(path) || self.lent.contains_key(path);
        let new: Vec<String> = targets.iter().map(|t| t.path.clone()).collect();
        let new: Vec<String> = new.into_iter().filter(|path| !open(path)).collect();
        if !new.is_empty() {
            quest.passes += 1;
            if quest.passes > MOST_PASSES {
                return self.give_up(id, Trouble::Outdated);
            }
            if matches!(quest.ask, Ask::Act { .. }) {
                (quest.method, quest.params) = (LIST, self.actions.params.clone());
            }
            return self.lend(id, new, true);
        }
        let (seen, open) = (quest.seen.clone(), self.known_of(&targets));
        self.work(id, async move {
            Done::Edited(id, then, edits::collect(targets, &open, &seen))
        });
    }

    /// The file a question is about still has the text it was asked about.
    fn current(&self, id: u64) -> bool {
        let quest = self.quests.get(&id);
        quest.is_some_and(|q| {
            self.docs
                .get(&q.path)
                .is_some_and(|d| d.version == q.version)
        })
    }

    fn known_of(&self, targets: &[Target]) -> edits::Open {
        let one = |t: &Target| Some((t.path.clone(), self.known(&t.path)?));
        targets.iter().filter_map(one).collect()
    }

    pub(super) fn edited(
        &mut self,
        id: u64,
        then: Option<(u64, usize)>,
        edit: Result<WorkspaceEdit, Trouble>,
    ) {
        // Something can have changed while the edit was put together.
        let fresh = |edit: &WorkspaceEdit| {
            let version = |path: &String| self.docs.get(path).map(|d| d.version);
            edit.open
                .iter()
                .all(|e| version(&e.path) == Some(e.version))
                && edit.closed.iter().all(|e| self.lent.contains_key(&e.path))
        };
        match edit {
            Ok(edit) if self.current(id) && fresh(&edit) => {
                self.finish(id, Answer::Edit { edit, then });
            }
            Ok(_) => self.give_up(id, Trouble::Outdated),
            Err(trouble) => self.give_up(id, trouble),
        }
    }

    // ------------------------------------------------ edits of a command

    /// `workspace/applyEdit`. `Err`: the answer, when it is no.
    pub(super) fn apply(&mut self, name: Value, edit: Value) -> Result<(), &'static str> {
        // Only as part of a command the user picked.
        let command = self.command.as_mut().ok_or("Nobody asked for it")?;
        let quest = self
            .quests
            .get_mut(&command.id)
            .ok_or("Nobody asked for it")?;
        if self.edits.len() >= MOST_EDITS {
            return Err("Too many edits at once");
        }
        let (workspace, token) = (self.workspace.clone(), process::fresh());
        let refuse = |shared: &Shared, trouble| {
            // The user hears of it.
            shared.host.emit(Update::Edit {
                workspace,
                token,
                edit: Err(trouble),
            });
            Err("The files have changed")
        };
        let targets = match edits::targets(&self.worktree, &edit) {
            Ok(targets) => targets,
            Err(trouble) => return refuse(&self.shared, trouble),
        };
        let open = |path: &String| self.docs.contains_key(path) || self.lent.contains_key(path);
        let new = targets.iter().map(|t| &t.path).filter(|path| !open(path));
        let new: Vec<String> = new.cloned().collect();
        if !new.is_empty() {
            quest.passes += 1;
            if command.edited || quest.passes > MOST_PASSES {
                return refuse(&self.shared, Trouble::Outdated);
            }
            command.wants.extend(new);
            return Err("It is asked for again with all files open");
        }
        command.edited |= !targets.is_empty();
        let (seen, open) = (quest.seen.clone(), self.known_of(&targets));
        self.edits.insert(token, name);
        job(&mut self.jobs, async move {
            Done::Pushed(token, edits::collect(targets, &open, &seen))
        });
        Ok(())
    }

    /// Answer the server's own request for an edit.
    pub(super) fn applied(&mut self, token: u64, applied: bool) {
        let (Some(link), Some(id)) = (&self.link, self.edits.remove(&token)) else {
            return;
        };
        let mut result = json!({ "applied": applied });
        if !applied {
            result["failureReason"] = "The files have changed".into();
        }
        link.client.respond(id, result);
        // The next edit of the same command is for what this one made.
        let seen = self.seen();
        let quest = self.command.as_ref().map(|c| c.id);
        if let Some(quest) = quest.and_then(|id| self.quests.get_mut(&id))
            && applied
        {
            quest.seen = seen;
        }
    }
}
