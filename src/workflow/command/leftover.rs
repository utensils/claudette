//! What an earlier run of the app left running when it ended.

use std::time::Duration;

use super::StartedCommand;
use super::tree::Tree;
use crate::process_tree::{self, ProcessInfo};

/// What became of a command that an earlier run of the app started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leftover {
    /// Nothing of it runs any more. Its pid may be another process's by now.
    NotRunning,
    /// The command ran, and was stopped with everything it started.
    Stopped,
    /// Something runs that the command may have started, or that may be the
    /// command itself when its start was not saved. Nothing proves that, so it
    /// was left alone. Do not run the command again without asking.
    ChildrenMayRun,
    /// It, or something it started, could not be stopped, or that cannot be
    /// told.
    StillRunning,
}

/// What one list of processes says.
enum Seen {
    Runs,
    /// See [`Leftover::ChildrenMayRun`].
    MayRun,
    Nothing,
    /// Not to be told, or it ended just now.
    Unclear,
}

/// Nothing outlives the start of the machine it ran in.
fn cannot_run(started: &StartedCommand) -> bool {
    let now = process_tree::boot_id();
    started.pid == 0 || (now.is_some() && started.boot_id.is_some() && now != started.boot_id)
}

/// Whether [`stop_leftover`] would find anything, without stopping it. Also
/// when that cannot be told.
pub(in crate::workflow) fn may_run(started: &StartedCommand) -> bool {
    !cannot_run(started) && !(0..2).all(|_| matches!(look(started), Seen::Nothing))
}

/// Stop a command that an earlier run of the app left behind, with everything
/// it started. A process that only has its pid is left alone.
/// Another Claudette that runs in it goes on.
pub async fn stop_leftover(started: &StartedCommand, grace: Duration) -> Leftover {
    stop(started, grace, Tree::left).await
}

/// The same for what this start of the app began: another Claudette in it ends
/// as well.
pub(in crate::workflow) async fn stop_own(started: &StartedCommand, grace: Duration) -> Leftover {
    stop(started, grace, Tree::new).await
}

async fn stop(
    started: &StartedCommand,
    grace: Duration,
    tree: fn(u32, Option<String>) -> Tree,
) -> Leftover {
    if cannot_run(started) {
        return Leftover::NotRunning;
    }
    // A process can end, or begin, while the list is made. So nothing is only
    // believed when it was seen twice.
    let mut nothing = false;
    for _ in 0..5 {
        match look(started) {
            Seen::Runs => {
                let tree = tree(started.pid, started.start_id.clone());
                return match tree.stop_in_background(grace).await {
                    Ok(true) => Leftover::Stopped,
                    _ => Leftover::StillRunning,
                };
            }
            Seen::MayRun => return Leftover::ChildrenMayRun,
            Seen::Nothing if nothing => return Leftover::NotRunning,
            Seen::Nothing => nothing = true,
            Seen::Unclear => nothing = false,
        }
    }
    Leftover::StillRunning
}

fn look(started: &StartedCommand) -> Seen {
    let Ok(all) = process_tree::running() else {
        return Seen::Unclear;
    };
    if all.iter().any(|p| p.pid == started.pid) {
        return match process_tree::start_id(started.pid) {
            None => Seen::Unclear,
            // Nothing to compare: it may be the command.
            Some(_) if started.start_id.is_none() => Seen::MayRun,
            now if now == started.start_id => Seen::Runs,
            // A pid is only given out again when nobody is in its session.
            Some(_) => Seen::Nothing,
        };
    }
    match all.iter().any(|p| may_be_child(p, started)) {
        true => Seen::MayRun,
        false => Seen::Nothing,
    }
}

/// On Windows, which has no sessions, only what the command started itself.
fn may_be_child(p: &ProcessInfo, started: &StartedCommand) -> bool {
    if cfg!(windows) {
        let began = started.start_id.as_ref().and_then(|id| id.parse().ok());
        return p.ppid == started.pid
            && process_tree::start_time_ms(p.pid)
                .zip(began)
                .is_none_or(|(child, command): (u64, u64)| child >= command);
    }
    process_tree::session_of(p.pid) == Some(started.pid)
}
