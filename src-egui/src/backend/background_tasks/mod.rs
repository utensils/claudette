//! One workspace transcript, shared by all sessions. Each background job
//! keeps its own reader. The newest live job owns the tab's Stop button.
mod mirror;
pub(super) mod monitor;
mod stream;

use claudette::agent::background::{
    AgentBackgroundTaskEvent, AgentBackgroundTaskEventKind as Kind, append_terminal_output_sync,
};
use claudette::agent::workflow_progress::REAPED_TASK_STATUS;
use claudette::agent::{AgentEvent, AgentSession};
use claudette::code_trust::in_use::UntilExit;
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::{Mutex, broadcast, oneshot};

use super::{Event, Worker, blocking, spawn_detached, with_db};
use crate::terminal::transcript;
use stream::{Change, Tracker};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub workspace_id: String,
    pub chat_session_id: String,
    pub task: Option<String>,
    pub command: String,
    pub started: std::time::Instant,
}

struct Active {
    pid: u32,
    tool: String,
    job: Job,
    _mirror: Option<oneshot::Sender<()>>,
}

type Outputs = HashMap<(String, String), (PathBuf, String)>;

#[derive(Default)]
pub struct Jobs {
    active: Mutex<Vec<Active>>,
    /// Output file and task id by chat and by task or Bash call id. Outlives
    /// the job, so its last lines can still be read.
    outputs: std::sync::Mutex<Outputs>,
}

impl Jobs {
    pub async fn running(&self, cs: &str, pid: u32) -> bool {
        self.active
            .lock()
            .await
            .iter()
            .any(|a| a.pid == pid && a.job.chat_session_id == cs)
    }

    async fn task_running(&self, cs: &str, task: &str) -> bool {
        self.active
            .lock()
            .await
            .iter()
            .any(|a| a.job.chat_session_id == cs && a.job.task.as_deref() == Some(task))
    }

    fn output(&self, cs: &str, id: &str) -> Option<(PathBuf, String)> {
        let outputs = self.outputs.lock().ok()?;
        outputs.get(&(cs.to_owned(), id.to_owned())).cloned()
    }

    fn remember_output(&self, cs: &str, tool: &str, task: &str, path: &str) {
        if let Ok(mut outputs) = self.outputs.lock() {
            for id in [tool, task] {
                let value = (PathBuf::from(path), task.to_owned());
                outputs.insert((cs.to_owned(), id.to_owned()), value);
            }
        }
    }
}

/// The end of a task's output file, if it is one of Claude Code's own.
pub(super) async fn read_tail(path: String, task: String, max: u64) -> Option<String> {
    blocking(move || {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = mirror::open_output(path.trim().as_ref(), &task).ok()?;
        let start = file.metadata().ok()?.len().saturating_sub(max);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.take(max).read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let cut = if start > 0 {
            format!("[output truncated to last {max} bytes]\n")
        } else {
            String::new()
        };
        (!text.trim().is_empty()).then(|| cut + &text)
    })
    .await
    .ok()
    .flatten()
}

/// Observe the session once, before the first stdin write. Drain the
/// broadcast separately while the consumer waits for SQLite or disk IO.
pub(super) fn watch(
    w: &Worker,
    session: &AgentSession,
    ws: &str,
    cs: &str,
    remote: super::turn::remote_control::Bridge,
    mut workers: super::subagents::Observer,
    in_use: UntilExit,
) -> oneshot::Sender<()> {
    let (cancel, mut stop) = oneshot::channel();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut events = session.subscribe();
    let emitter = w.emitter.clone();
    let chat = cs.to_owned();
    spawn_detached(async move {
        let mut tracker = Tracker::default();
        loop {
            let event = tokio::select! {
                _ = &mut stop => break,
                event = events.recv() => event,
            };
            match event {
                Ok(AgentEvent::ProcessExited(_)) | Err(broadcast::error::RecvError::Closed) => {
                    break;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    workers.lagged();
                    tracker = Tracker::default();
                    tracing::warn!(target: "claudette::terminal","missed shell events");
                }
                Ok(ev) => {
                    remote.observe(&emitter, &chat, &ev);
                    workers.observe(&ev);
                    for change in tracker.observe(ev) {
                        if tx.send(change).is_err() {
                            remote.close(&emitter, &chat);
                            return;
                        }
                    }
                }
            }
        }
        remote.close(&emitter, &chat);
        // Nobody may look at the chat for hours after its process died.
        drop(in_use);
    });
    let (w, ws, cs, pid) = (w.clone(), ws.to_owned(), cs.to_owned(), session.pid());
    spawn_detached(async move {
        while let Some(change) = rx.recv().await {
            apply(&w, &ws, &cs, pid, change).await;
        }
        apply(&w, &ws, &cs, pid, Change::Exit).await;
    });
    cancel
}

struct Update {
    cs: String,
    task: Option<String>,
    status: String,
    summary: Option<String>,
    kind: Kind,
}

impl Update {
    fn running(a: &Active, kind: Kind) -> Self {
        Self {
            cs: a.job.chat_session_id.clone(),
            task: Some(a.job.task.as_ref().unwrap_or(&a.tool).clone()),
            status: "running".into(),
            summary: Some(a.job.command.clone()),
            kind,
        }
    }
}

/// A manual reveal preserves the owner. A new background command
/// deliberately takes over the same row and output file.
async fn persist(w: &Worker, ws: &str, u: Update) -> Result<(), String> {
    let ws = ws.to_owned();
    let tab = with_db(w, move |db| {
        let tab = super::terminal::ensure_transcript(db, &ws, &u.cs)?;
        if tab.agent_chat_session_id.as_deref() != Some(&u.cs) {
            let path = transcript::path(&ws).ok_or("Invalid workspace id")?;
            db.update_agent_shell_terminal_tab_session(tab.id, &u.cs, &path.to_string_lossy())
                .map_err(|e| e.to_string())?;
        }
        db.update_agent_shell_terminal_tab_status(
            &u.cs,
            u.task.as_deref(),
            &u.status,
            u.summary.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        let tab = db
            .get_agent_shell_terminal_tab_by_workspace(&ws)
            .map_err(|e| e.to_string())?
            .ok_or("Missing terminal tab")?;
        Ok(AgentBackgroundTaskEvent {
            kind: u.kind,
            workspace_id: ws,
            chat_session_id: u.cs,
            tab,
        })
    })
    .await?;
    w.emitter.emit(Event::BackgroundTask(Box::new(tab)));
    Ok(())
}

async fn append(ws: &str, text: String) {
    if let Some(path) = transcript::path(ws)
        && let Ok(Err(e)) =
            blocking(move || append_terminal_output_sync(&path, text.as_bytes())).await
    {
        tracing::warn!(target:"claudette::terminal",error=%e,"failed to append Bash output");
    }
}

async fn apply(w: &Worker, ws: &str, cs: &str, pid: u32, change: Change) {
    // Serialize changes from different chat sessions sharing a terminal.
    let mut active = w.runtime.shell_tasks.active.lock().await;
    let owner =
        |a: &Active| a.job.workspace_id == ws && a.job.chat_session_id == cs && a.pid == pid;
    let mut changed = false;
    let mut update = match change {
        Change::Start { tool, bash } => {
            let command = bash.command.unwrap_or_else(|| "Bash".into());
            append(ws, format!("\r\n$ {}\r\n", transcript::crlf(&command))).await;
            if bash.run_in_background {
                if active.iter().any(|a| owner(a) && a.tool == tool) {
                    return;
                }
                active.push(Active {
                    pid,
                    tool,
                    job: Job {
                        workspace_id: ws.into(),
                        chat_session_id: cs.into(),
                        task: None,
                        command,
                        started: std::time::Instant::now(),
                    },
                    _mirror: None,
                });
                changed = true;
                Update::running(active.last().unwrap(), Kind::Starting)
            } else {
                Update {
                    cs: cs.into(),
                    task: None,
                    status: "starting".into(),
                    summary: Some(command),
                    kind: Kind::Starting,
                }
            }
        }
        Change::Bound { tool, binding } => {
            let Some(a) = active
                .iter_mut()
                .find(|a| owner(a) && a.tool == tool && a.job.task.is_none())
            else {
                return;
            };
            a.job.task = Some(binding.task_id.clone());
            w.runtime.shell_tasks.remember_output(
                cs,
                &tool,
                &binding.task_id,
                &binding.output_path,
            );
            if let Some(dest) = transcript::path(ws) {
                let id = ws.to_owned();
                let tab = with_db(w, move |db| {
                    db.get_agent_shell_terminal_tab_by_workspace(&id)
                        .map_err(|e| e.to_string())
                })
                .await
                .ok()
                .flatten()
                .map(|t| t.id);
                a._mirror = Some(mirror::start(
                    binding.output_path.into(),
                    binding.task_id,
                    dest,
                    tab,
                ));
            }
            changed = true;
            Update::running(a, Kind::Bound)
        }
        Change::Result { tool, text, error } => {
            if !text.is_empty() {
                let mut bytes = transcript::crlf(&text);
                if !bytes.ends_with("\r\n") {
                    bytes.push_str("\r\n");
                }
                append(ws, bytes).await;
            }
            if let Some(index) = active
                .iter()
                .position(|a| owner(a) && a.tool == tool && a.job.task.is_none())
            {
                active.remove(index);
                changed = true;
            }
            Update {
                cs: cs.into(),
                task: None,
                status: if error { "failed" } else { "completed" }.into(),
                summary: Some(
                    text.lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(240)
                        .collect(),
                ),
                kind: Kind::Status,
            }
        }
        Change::Done {
            task,
            tool,
            status,
            summary,
        } => {
            let Some(index) = active.iter().position(|a| {
                owner(a)
                    && match &a.job.task {
                        Some(id) => id == &task,
                        None => tool.as_deref() == Some(a.tool.as_str()) || a.tool == task,
                    }
            }) else {
                return;
            };
            let a = active.remove(index);
            changed = true;
            Update {
                cs: cs.into(),
                task: Some(task),
                status,
                summary: summary.or(Some(a.job.command)),
                kind: Kind::Status,
            }
        }
        Change::Exit => {
            let Some(a) = active.iter().rfind(|a| owner(a)) else {
                return;
            };
            let task = a.job.task.clone();
            active.retain(|a| !owner(a));
            changed = true;
            Update {
                cs: cs.into(),
                task,
                status: REAPED_TASK_STATUS.into(),
                summary: Some("Agent session ended".into()),
                kind: Kind::Status,
            }
        }
    };
    if changed {
        w.emitter.emit(Event::ShellJobs(
            active.iter().map(|a| a.job.clone()).collect(),
        ));
    }
    if let Some(current) = active.iter().rfind(|a| a.job.workspace_id == ws) {
        // An ordinary command must never clear a live task binding.
        if !changed {
            return;
        }
        if update.cs != current.job.chat_session_id
            || update.task.as_ref() != Some(current.job.task.as_ref().unwrap_or(&current.tool))
        {
            update = Update::running(current, Kind::Bound);
        }
    }
    if let Err(e) = persist(w, ws, update).await {
        tracing::warn!(target:"claudette::terminal",error=%e,"could not update task status");
    }
}

/// UI and CLI use the same task-scoped control request. Never send SIGINT
/// to the session or to the terminal's unrelated interactive PTY.
pub async fn stop(w: &Worker, cs: String, task: String, require_live: bool) -> Result<(), String> {
    let (session, ws) = {
        let sessions = w.runtime.sessions.lock().await;
        let live = sessions.get(&cs).ok_or("Agent session is not running")?;
        (live.session.clone(), live.workspace_id.clone())
    };
    let pid = session.pid();
    if require_live
        && !w.runtime.shell_tasks.active.lock().await.iter().any(|a| {
            a.pid == pid && a.job.chat_session_id == cs && a.job.task.as_ref() == Some(&task)
        })
    {
        return Err("This task is no longer running".into());
    }
    session.send_task_stop(&task).await?;
    apply(
        w,
        &ws,
        &cs,
        pid,
        Change::Done {
            task,
            tool: None,
            status: "stopped".into(),
            summary: Some("Stopped by user".into()),
        },
    )
    .await;
    Ok(())
}

/// `StopAgentsButton`: stop each, then say once what could not be stopped.
/// A subagent is no shell job, so the list of those says nothing about it.
pub async fn stop_agents(w: &Worker, cs: String, tasks: Vec<String>) {
    let mut errors = Vec::new();
    for task in tasks {
        errors.extend(stop(w, cs.clone(), task, false).await.err());
    }
    report_unstopped(w, &errors);
}

pub fn report_unstopped(w: &Worker, errors: &[String]) {
    if let Some(error) = errors.first() {
        let args: [(&str, &dyn std::fmt::Display); 2] =
            [("count", &errors.len()), ("error", error)];
        let text = crate::i18n::tf("chat", "agents_stop_all_failed", &args);
        w.emitter.toast(crate::backend::ToastKind::Error, text);
    }
}

#[cfg(test)]
mod tests;
