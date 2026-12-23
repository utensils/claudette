//! Ending a process together with what it started (`subprocess_cleanup.rs`).
//! Dev servers and watchers detach into their own groups, so signalling the
//! agent or shell alone leaves them running after quit.

use std::time::Duration;

use claudette::process_tree::{ProcessId, all_descendants};

/// Stop `roots` and every descendant.
pub async fn stop_trees(roots: Vec<u32>) {
    let roots = roots.into_iter().map(ProcessId::of).collect();
    let (all, _) = with_descendants(roots).await;
    stop(&all).await;
}

/// What [`end_trees`] could not stop.
#[derive(Debug)]
pub struct Survivors {
    /// Try again with these: a child whose parent is gone can't be found.
    pub processes: Vec<ProcessId>,
    pub reason: String,
}

/// [`stop_trees`], but `Err` unless every one of them is gone.
pub async fn end_trees(roots: Vec<ProcessId>) -> Result<(), Survivors> {
    end_with(roots, stop).await
}

async fn end_with(
    roots: Vec<ProcessId>,
    stop: impl AsyncFnOnce(&[ProcessId]),
) -> Result<(), Survivors> {
    let (all, unread) = with_descendants(roots).await;
    if let Some(reason) = unread {
        // Their parents stay, or the ones that were not found would be lost.
        return Err(Survivors {
            processes: all,
            reason,
        });
    }
    stop(&all).await;
    // A killed process takes a moment to go.
    for _ in 0..40 {
        if !all.iter().any(|p| p.is_running()) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let processes: Vec<ProcessId> = all.into_iter().filter(|p| p.is_running()).collect();
    if processes.is_empty() {
        return Ok(());
    }
    let pids: Vec<String> = processes.iter().map(|p| p.pid.to_string()).collect();
    Err(Survivors {
        reason: format!("still running: {}", pids.join(", ")),
        processes,
    })
}

/// `roots` that still run with everything they started, and why that may not
/// be all of it. Collected before anything dies: orphans re-parent and drop out
/// of reach.
async fn with_descendants(roots: Vec<ProcessId>) -> (Vec<ProcessId>, Option<String>) {
    let given = roots.clone();
    let collect = move || {
        let mut all: Vec<ProcessId> = Vec::new();
        let mut unread = None;
        for root in roots.into_iter().filter(|p| p.is_running()) {
            let found = list(root.pid).unwrap_or_else(|e| {
                unread = Some(format!("the process list can't be read: {e}"));
                Vec::new()
            });
            for process in [root]
                .into_iter()
                .chain(found.iter().map(|p| ProcessId::of(p.pid)))
            {
                if !all.contains(&process) {
                    all.push(process);
                }
            }
        }
        (all, unread)
    };
    tokio::task::spawn_blocking(collect)
        .await
        .unwrap_or_else(|e| (given, Some(e.to_string())))
}

fn list(pid: u32) -> std::io::Result<Vec<claudette::process_tree::ProcessInfo>> {
    #[cfg(test)]
    if UNREADABLE.lock().unwrap().contains(&pid) {
        return Err(std::io::Error::other("test"));
    }
    all_descendants(pid)
}

/// Processes whose children can't be listed.
#[cfg(test)]
pub(in crate::backend) static UNREADABLE: std::sync::Mutex<Vec<u32>> =
    std::sync::Mutex::new(Vec::new());

async fn stop(all: &[ProcessId]) {
    let mut set = tokio::task::JoinSet::new();
    for pid in all.iter().map(|p| p.pid).filter(|&p| p > 1) {
        set.spawn(async move {
            let _ = claudette::agent::stop_agent_graceful(pid).await;
        });
    }
    while set.join_next().await.is_some() {}
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_process_that_does_not_stop_is_reported_and_can_be_tried_again() {
        let mut child = claudette::process::std_command("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let process = ProcessId::of(child.id());
        let left = end_with(vec![process], async |_| ()).await.unwrap_err();
        assert_eq!(left.processes, [process]);
        assert!(left.reason.contains(&child.id().to_string()));
        // Dead is enough, nobody has to have reaped it.
        end_trees(left.processes).await.unwrap();
        assert!(!process.is_running());
        child.wait().unwrap();
        end_trees(vec![process]).await.unwrap();
    }

    #[tokio::test]
    async fn stops_what_the_root_started() {
        let mut root = claudette::process::command("/bin/sh")
            .args(["-c", "sleep 60 & wait"])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = root.id().unwrap();
        let mut child = None;
        for _ in 0..100 {
            child = all_descendants(pid).unwrap().first().map(|p| p.pid);
            if child.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let child = i32::try_from(child.expect("the shell's child")).unwrap();
        let reaper = tokio::spawn(async move { root.wait().await });
        stop_trees(vec![pid]).await;
        reaper.await.unwrap().unwrap();
        // SAFETY: signal 0 only probes the pid.
        assert_ne!(unsafe { libc::kill(child, 0) }, 0, "grandchild survived");
    }
}
