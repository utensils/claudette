//! A command's process with everything it started, and how to end them all.

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use super::spared::Spared;
use crate::process_tree;

/// How often to look whether everything is gone.
const LOOK_AGAIN: Duration = Duration::from_millis(25);
/// How long to go on killing. Only something that may not be killed, or that
/// the kernel holds, is still there after it.
const FORCE_FOR: Duration = Duration::from_secs(10);

/// The process with the pid `root`, everything below it, and on Unix
/// everything in the session it leads, also after `root` itself ended. A
/// program that began a session of its own and whose parent is gone, such as
/// the server of a build tool, left on purpose and is not part of it.
pub(super) struct Tree {
    root: u32,
    /// `None` when it had ended before anybody could ask.
    root_start_id: Option<String>,
    root_started_ms: Option<u64>,
    /// What belongs to it and runs, by pid, with its
    /// [`start_id`](process_tree::start_id). Kept between looks: a process
    /// whose parent was killed cannot be found by its parent any more.
    members: HashMap<u32, String>,
    /// This process runs in it, or it is another Claudette's: see [`Spared`].
    untouchable: bool,
    /// An earlier start of the app began it. Another Claudette in it goes on.
    was_left: bool,
}

impl Tree {
    pub(super) fn new(root: u32, root_start_id: Option<String>) -> Self {
        Self {
            root,
            root_start_id,
            root_started_ms: process_tree::start_time_ms(root),
            members: HashMap::new(),
            untouchable: false,
            was_left: false,
        }
    }

    /// What an earlier start of the app left.
    pub(super) fn left(root: u32, root_start_id: Option<String>) -> Self {
        Self {
            was_left: true,
            ..Self::new(root, root_start_id)
        }
    }

    /// Look for members, and forget those that ended.
    fn look(&mut self) -> io::Result<()> {
        let all = process_tree::running()?;
        let listed = all.iter().any(|p| p.pid == self.root);
        // `None` is one that ended just now, which is still ours.
        let now = process_tree::start_id(self.root);
        let is_strangers = listed && now.is_some() && now != self.root_start_id;

        self.members
            .retain(|pid, id| process_tree::start_id(*pid).as_ref() == Some(id));
        let mut roots: Vec<u32> = self.members.keys().copied().collect();
        if !is_strangers {
            let members = all.iter().filter(|p| {
                p.pid == self.root
                    || process_tree::session_of(p.pid) == Some(self.root)
                    || self.is_orphan(p, listed)
            });
            roots.extend(members.map(|p| p.pid));
        }
        // Again from the list: on Windows an ended process can still be asked
        // for its start.
        let found = process_tree::with_descendants(&all, &roots);
        // Every signal is for a member, so this is the one place that decides.
        let spared = match self.was_left {
            true => Spared::of_left(&all),
            false => Spared::now(&all),
        };
        let spared = spared.ok_or(io::ErrorKind::NotFound)?;
        let allowed = spared.allow((!is_strangers).then_some(self.root), found);
        self.untouchable = allowed.is_none();
        let found = allowed.unwrap_or_default();
        self.members.retain(|pid, _| found.contains(pid));
        for pid in found {
            if let Some(id) = process_tree::start_id(pid) {
                self.members.entry(pid).or_insert(id);
            }
        }
        Ok(())
    }

    /// Windows has no sessions, but there a process goes on naming its parent
    /// after that one ended. Older than the parent, it means an earlier process
    /// with that pid.
    fn is_orphan(&self, p: &process_tree::ProcessInfo, root_runs: bool) -> bool {
        cfg!(windows)
            && !root_runs
            && p.ppid == self.root
            && process_tree::start_time_ms(p.pid)
                .zip(self.root_started_ms)
                .is_some_and(|(child, root)| child >= root)
    }

    /// Whether nothing of it runs any more. False when that cannot be told. One
    /// list can miss a process that began while it was made, so it takes two.
    fn is_gone(&mut self) -> bool {
        (0..2).all(|_| self.look().is_ok() && self.members.is_empty() && !self.untouchable)
    }

    fn signal(&self, force: bool) {
        // Asked again right before: a pid may be somebody else's by now.
        let pids: Vec<u32> = self
            .members
            .iter()
            .filter(|(pid, id)| process_tree::start_id(**pid).as_ref() == Some(*id))
            .map(|(pid, _)| *pid)
            .collect();
        if !pids.is_empty() {
            #[cfg(test)]
            only_younger_than_this_test(&pids);
            send(&pids, force);
        }
    }

    /// Ask everything to quit, without waiting for it.
    pub(super) fn ask_to_quit(&mut self) {
        let _ = self.look();
        self.signal(false);
    }

    /// Ask everything to quit, and kill what is left after `grace`. False when
    /// something still runs, or when that cannot be told. Blocks.
    fn stop(mut self, grace: Duration) -> bool {
        if self.is_gone() {
            return true;
        }
        if self.untouchable {
            return false;
        }
        self.signal(false);
        let force_at = Instant::now() + grace;
        while Instant::now() < force_at {
            std::thread::sleep(LOOK_AGAIN);
            if self.is_gone() {
                return true;
            }
        }
        let give_up_at = Instant::now() + FORCE_FOR;
        while Instant::now() < give_up_at {
            // Again each time: something may just have been started.
            self.signal(true);
            std::thread::sleep(LOOK_AGAIN);
            if self.is_gone() {
                return true;
            }
        }
        false
    }

    /// [`Self::stop`] on a thread of its own, which goes on when nobody waits
    /// for the answer and needs no async runtime.
    pub(super) fn stop_in_background(self, grace: Duration) -> oneshot::Receiver<bool> {
        let (tell, stopped) = oneshot::channel();
        let thread = std::thread::Builder::new().name("command-stop".into());
        if let Err(error) = thread.spawn(move || {
            let _ = tell.send(self.stop(grace));
        }) {
            tracing::error!(target: "claudette::workflow", %error, "could not stop a command");
        }
        stopped
    }
}

/// A test that breaks what is above must not reach anything that matters.
#[cfg(test)]
fn only_younger_than_this_test(pids: &[u32]) {
    let me = process_tree::start_time_ms(std::process::id()).unwrap();
    for pid in pids {
        let began = process_tree::start_id(*pid).map(|_| process_tree::start_time_ms(*pid));
        // `None` inside is a setuid program, which a test starts itself.
        assert!(
            *pid > 1
                && *pid != std::process::id()
                && !matches!(began, Some(Some(began)) if began < me),
            "a test would end the process {pid}"
        );
    }
}

#[cfg(unix)]
fn send(pids: &[u32], force: bool) {
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    for pid in pids {
        if let Ok(pid) = libc::pid_t::try_from(*pid) {
            // SAFETY: kill takes any pid. It is above 0, so not a group.
            unsafe { libc::kill(pid, signal) };
        }
    }
}

/// Without `/T`: that would follow parent pids without checking whether they
/// were reused. Console programs ignore the polite form.
#[cfg(windows)]
fn send(pids: &[u32], force: bool) {
    let mut taskkill = crate::process::std_command("taskkill");
    for pid in pids {
        taskkill.args(["/PID", &pid.to_string()]);
    }
    if force {
        taskkill.arg("/F");
    }
    // Captured, and what it says is not needed: the next look tells.
    let _ = taskkill.output();
}

#[cfg(not(any(unix, windows)))]
fn send(_pids: &[u32], _force: bool) {}
