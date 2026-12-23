//! Subagent runs (`claudette::db::subagent`), child CLI runs
//! (`claudette::db::child_run`) and the live agent process list, for the
//! Agents panel and the transcript's subagent cards.

use claudette::agent::{
    AgentEvent, AgentSession, ChildControlReplay, StreamEvent, subagent_tracking::SubagentTracker,
};
use claudette::model::SubagentRunUpdate;

use super::{Event, Worker, with_db};

/// Fold one provider observation into the session's run table and tell the
/// UI when the stored row changed.
pub async fn persist(
    w: &Worker,
    chat_session_id: &str,
    generation: i64,
    update: SubagentRunUpdate,
) {
    let cs = chat_session_id.to_string();
    if let Ok(Some(row)) = with_db(w, move |db| {
        db.observe_subagent(&cs, generation, &update)
            .map_err(|e| e.to_string())
    })
    .await
    {
        w.emitter.emit(Event::SubagentRun(row));
    }
}

/// Hydrate a session's persisted subagent and child runs. Open child runs
/// whose launcher is gone are marked `lost` first, only in the instance that
/// owns the data dir.
pub async fn load(w: &Worker, chat_session_id: String) {
    let cs = chat_session_id.clone();
    let (db_path, exclusive) = (w.db_path.clone(), crate::os::background::enabled());
    let result = with_db(w, move |db| {
        if exclusive {
            for row in super::startup::reconcile_child_runs(db, &db_path, Some(&cs))
                .map_err(|e| e.to_string())?
            {
                super::remote::bus::publish(
                    super::remote::bus::CHILD_RUN_UPDATED_EVENT,
                    serde_json::to_value(&row).unwrap_or_default(),
                );
            }
        }
        let runs = db.list_subagent_runs(&cs).map_err(|e| e.to_string())?;
        let children = db.list_child_runs(&cs).map_err(|e| e.to_string())?;
        Ok((runs, children))
    })
    .await;
    if let Ok((runs, children)) = result {
        w.emitter.emit(Event::SubagentRuns {
            chat_session_id,
            runs,
            children,
        });
    }
}

/// Every other session of a workspace, archived ones too, with the task
/// lists its saved turns and runs add up to.
pub async fn load_history(w: &Worker, workspace_id: String, skip: Option<String>, asked: u64) {
    let ws = workspace_id.clone();
    let rows = with_db(w, move |db| {
        let sessions = db
            .list_chat_sessions_for_workspace(&ws, true)
            .map_err(|e| e.to_string())?;
        let others = sessions
            .into_iter()
            .filter(|c| Some(&c.id) != skip.as_ref());
        Ok(others
            .map(|c| {
                let turns = db
                    .list_completed_turns_for_session(&c.id)
                    .unwrap_or_default();
                let runs = db.list_subagent_runs(&c.id).unwrap_or_default();
                crate::tasks::reduce(c, &turns, &runs)
            })
            .collect())
    })
    .await
    .unwrap_or_else(|e: String| {
        tracing::warn!(target: "claudette::egui", error = %e, "could not load task history");
        Vec::new()
    });
    w.emitter.emit(Event::TaskHistory {
        workspace_id,
        asked,
        rows,
    });
}

/// Process-scoped observations. A worker can outlive the parent's Result,
/// including while the parent has no active chat turn. Piggyback on the
/// shell listener's broadcast drain so text deltas aren't cloned again.
pub(super) struct Observer {
    receipts: super::turn::progress::Receipts,
    tracker: SubagentTracker,
    replay: Option<ChildControlReplay>,
    tx: tokio::sync::mpsc::UnboundedSender<Change>,
    review: ReviewWatch,
}

/// Tells a pull request review what its child agents do, in and between
/// turns.
struct ReviewWatch {
    w: Worker,
    session: String,
    pid: u32,
}

impl ReviewWatch {
    fn observe(&self, event: &AgentEvent) {
        super::review::turn::observe_process(&self.w, &self.session, self.pid, event);
    }
}

enum Change {
    Progress(super::turn::progress::Signal),
    Update(SubagentRunUpdate),
    Request(Box<StreamEvent>),
    Resolved(String),
    Disconnected,
}

impl Observer {
    pub(super) fn new(
        w: &Worker,
        session: &AgentSession,
        cs: &str,
        repo: &str,
        generation: i64,
        progress: super::turn::progress::Store,
    ) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (w, cs, repo) = (w.clone(), cs.to_owned(), repo.to_owned());
        let review = ReviewWatch {
            w: w.clone(),
            session: cs.clone(),
            pid: session.pid(),
        };
        super::spawn_detached(async move {
            while let Some(change) = rx.recv().await {
                apply(&w, &cs, &repo, generation, change, &progress).await;
            }
            progress.close(&w, &cs, generation).await;
            disconnect(&w, &cs, generation).await;
        });
        let mut this = Self {
            receipts: Default::default(),
            tracker: SubagentTracker::default(),
            replay: session.child_control_replay(),
            tx,
            review,
        };
        this.reconcile(true);
        this
    }

    pub(super) fn observe(&mut self, event: &AgentEvent) {
        self.receipts.read(event, |signal| {
            let _ = self.tx.send(Change::Progress(signal));
        });
        if matches!(
            event,
            AgentEvent::SubagentControl(_) | AgentEvent::SubagentControlResolved { .. }
        ) {
            self.reconcile(false);
            return;
        }
        self.review.observe(event);
        if let Some(update) = self.tracker.observe(event) {
            let _ = self.tx.send(Change::Update(update));
        }
    }

    pub(super) fn lagged(&mut self) {
        let _ = self.tx.send(Change::Disconnected);
        self.reconcile(true);
    }

    fn reconcile(&mut self, after_lag: bool) {
        if let Some(replay) = &mut self.replay {
            let changes = replay.reconcile(after_lag);
            self.send(changes);
        }
    }

    fn send(&self, changes: Vec<AgentEvent>) {
        for event in changes {
            // A child that waits for an approval is not a silent one.
            self.review.observe(&event);
            let change = match event {
                AgentEvent::SubagentControl(request) => Change::Request(Box::new(request)),
                AgentEvent::SubagentControlResolved { tool_use_id } => {
                    Change::Resolved(tool_use_id)
                }
                AgentEvent::SubagentRun(update) => Change::Update(update),
                _ => continue,
            };
            let _ = self.tx.send(change);
        }
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        super::review::turn::process_gone(&self.review.session, self.review.pid);
        if let Some(replay) = &mut self.replay {
            let changes = replay.finish();
            self.send(changes);
        }
    }
}

async fn apply(
    w: &Worker,
    cs: &str,
    repo: &str,
    generation: i64,
    change: Change,
    progress: &super::turn::progress::Store,
) {
    match change {
        Change::Progress(signal) => progress.observe(w, cs, generation, signal).await,
        Change::Update(update) => persist(w, cs, generation, update).await,
        Change::Disconnected => disconnect(w, cs, generation).await,
        Change::Resolved(tool) => {
            // The caller may have claimed the prompt before the provider
            // acknowledged the response. Paired clients still need the event.
            super::remote::bus::publish(
                "subagent-control-resolved",
                serde_json::json!({"chat_session_id":cs,"tool_use_id":tool}),
            );
            if w.runtime.resolve_child(cs, &tool, generation) {
                super::mcp_bridge::resolved(w, cs, vec![tool]);
            }
        }
        Change::Request(request) => {
            // A provider may reuse a request id on a new connection.
            let session = w
                .runtime
                .sessions
                .lock()
                .await
                .get(cs)
                .filter(|live| live.generation == generation)
                .map(|live| live.session.clone());
            if let Some(session) = session {
                let allowed = super::turn::always_allowed(w, repo).await;
                super::turn::route_control(w, cs, &session, &request, &allowed, Some(generation))
                    .await;
            }
        }
    }
}

async fn disconnect(w: &Worker, cs: &str, generation: i64) {
    let cs = cs.to_owned();
    match with_db(w, move |db| {
        db.disconnect_subagent_process(&cs, generation)
            .map_err(|e| e.to_string())
    })
    .await
    {
        Ok(rows) => {
            for row in rows {
                w.emitter.emit(Event::SubagentRun(row));
            }
        }
        Err(e) => {
            tracing::warn!(target:"claudette::egui",error=%e,"could not mark worker runs disconnected")
        }
    }
}

/// Start only in response to a turn. Sampling and argument filtering use
/// the same core implementation everywhere.
pub(super) fn watch_processes(w: &Worker, cs: &str, session: &AgentSession) {
    use claudette::process_watch::{SAMPLE_INTERVAL, watch_root};
    let pid = session.pid();
    let runtime = std::sync::Arc::downgrade(&w.runtime);
    let running = w.running.clone();
    let emitter = w.emitter.clone();
    let chat = cs.to_owned();
    w.runtime.process_watch.start(
        cs,
        pid,
        Some(session.subscribe()),
        SAMPLE_INTERVAL,
        claudette::process_tree::descendants,
        move || {
            let (runtime, running, chat) = (runtime.clone(), running.clone(), chat.clone());
            async move {
                let Some(runtime) = runtime.upgrade() else {
                    return false;
                };
                let root = runtime
                    .sessions
                    .lock()
                    .await
                    .get(&chat)
                    .map(|l| l.session.pid());
                if root != Some(pid) {
                    return false;
                }
                let active = running.lock().ok().and_then(|m| m.get(&chat).copied());
                watch_root(root, active, runtime.shell_tasks.running(&chat, pid).await) == Some(pid)
            }
        },
        move |snapshot| emitter.emit(Event::ChildProcesses(snapshot.clone())),
    );
}

/// Both local and paired clients set a session-scoped flag. The launcher
/// polls and owns termination. Never signal a pid from a sampled tree.
pub(super) async fn request_stop(w: &Worker, cs: String, id: String) -> Result<(), String> {
    let session = cs.clone();
    let changed = with_db(w, move |db| {
        claudette::child_run::remote::request_stop(db, &session, &id)
    })
    .await?;
    if let Some(run) = changed {
        super::remote::forward::child_runs_updated([&run]);
    }
    load(w, cs).await;
    Ok(())
}

pub(super) fn paired_snapshot(w: &Worker, cs: &str) -> serde_json::Value {
    let mut value = serde_json::to_value(w.runtime.process_watch.snapshot(cs)).unwrap_or_default();
    claudette::process_watch::redact_for_remote(&mut value);
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    use claudette::agent::parse_stream_line;
    use claudette::db::Database;

    /// A re-review waits for the children this reports, in and between turns.
    #[tokio::test]
    async fn the_process_watcher_reports_to_the_review() {
        let f = crate::backend::turn::test_live::Fixture::new();
        let cs = uuid::Uuid::new_v4().to_string();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut observer = Observer {
            receipts: Default::default(),
            tracker: SubagentTracker::default(),
            replay: None,
            tx,
            review: ReviewWatch {
                w: f.w.clone(),
                session: cs.clone(),
                pid: 1,
            },
        };
        let live = || crate::backend::review::turn::has_live_children(&cs);
        let started = r#"{"type":"system","subtype":"task_started","tool_use_id":"a","task_id":"t","description":"d"}"#;
        let ended = r#"{"type":"system","subtype":"task_notification","task_id":"t","tool_use_id":"a","status":"completed","summary":"s"}"#;
        for (line, expected) in [(started, true), (ended, false), (started, true)] {
            observer.observe(&AgentEvent::Stream(parse_stream_line(line).unwrap()));
            assert_eq!(live(), expected);
        }
        drop(observer);
        assert!(!live(), "the process is gone");
        // What a child asks comes another way. Without it a child that waits
        // for an approval is taken for a silent one.
        let src = include_str!("subagents.rs");
        let (_, send) = src.split_once("fn send(&self, changes").unwrap();
        let (send, _) = send.split_once("let _ = self.tx.send").unwrap();
        assert!(send.contains("self.review.observe(&event);"));
    }

    #[tokio::test]
    async fn worker_finishes_after_the_parent_result_and_survives_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        let cs = db.create_chat_session("w").unwrap().id;
        let generation = db.begin_subagent_generation(&cs).unwrap();
        let (emitter, events) = super::super::Emitter::test_pair();
        let w = Worker {
            db_path,
            emitter,
            running: Default::default(),
            runtime: Default::default(),
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut observer = Observer {
            receipts: Default::default(),
            tracker: SubagentTracker::default(),
            replay: None,
            tx,
            review: ReviewWatch {
                w: w.clone(),
                session: cs.clone(),
                pid: 1,
            },
        };
        for raw in [
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","name":"Agent","id":"agent-1"}}}"#,
            r#"{"type":"system","subtype":"task_started","tool_use_id":"agent-1","task_id":"review","description":"Review notes"}"#,
            r#"{"type":"result","subtype":"success"}"#,
            r#"{"type":"system","subtype":"task_progress","task_id":"review","tool_use_id":"agent-1","description":"Checking two notes"}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"review","tool_use_id":"agent-1","status":"completed","summary":"Checked both"}"#,
        ] {
            observer.observe(&AgentEvent::Stream(parse_stream_line(raw).unwrap()));
        }
        drop(observer);
        while let Some(change) = rx.recv().await {
            apply(&w, &cs, "r", generation, change, &Default::default()).await;
        }
        disconnect(&w, &cs, generation).await;
        let statuses = events
            .try_iter()
            .filter_map(|e| match e {
                Event::SubagentRun(row) => row.native.status,
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(statuses, ["running", "running", "completed"]);
        load(&w, cs.clone()).await;
        let Some(Event::SubagentRuns { runs, .. }) = events.try_iter().next() else {
            panic!("missing history")
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].native.status.as_deref(), Some("completed"));
        assert_eq!(runs[0].native.summary.as_deref(), Some("Checked both"));
        let generation2 = db.begin_subagent_generation(&cs).unwrap();
        persist(
            &w,
            &cs,
            generation2,
            SubagentRunUpdate {
                harness: "claude".into(),
                run_id: "next".into(),
                status: Some("running".into()),
                ..Default::default()
            },
        )
        .await;
        disconnect(&w, &cs, generation).await;
        assert_eq!(
            db.list_subagent_runs(&cs).unwrap()[1]
                .native
                .status
                .as_deref(),
            Some("running")
        );
        disconnect(&w, &cs, generation2).await;
        assert_eq!(
            db.list_subagent_runs(&cs).unwrap()[1]
                .native
                .status
                .as_deref(),
            Some("disconnected")
        );
    }
}
