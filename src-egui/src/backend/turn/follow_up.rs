//! A persistent Claude process can answer a task notification or accept
//! a Remote Control prompt. The core router owns the boundaries, including a user
//! send taking over mid-turn. Never guess from a second broadcast reader.
use std::sync::{Arc, Weak};
use std::time::Duration;

use claudette::agent::detached_turn::{DetachedTurnEnd, DetachedTurnSignal};
use claudette::agent::{AgentEvent, AgentSession, StreamEvent};
use claudette::usage::turn_attribution::TurnUsageRecorder;

use super::{Event, TurnOwnerGuard, TurnUpdate, Worker, recording, usage, with_db};
use crate::backend::{self, factory::live::orchestrator::TurnObserver, remote::bus};

pub(in crate::backend) struct Process {
    workspace: String,
    chat: String,
    repo: String,
    worktree: String,
    generation: i64,
    // The watcher must not keep the process or its sender alive.
    session: Weak<AgentSession>,
    attribution: TurnUsageRecorder,
}

pub(super) fn watch(
    w: &Worker,
    ctx: &super::TurnContext,
    chat: &str,
    session: &Arc<AgentSession>,
    generation: i64,
    attribution: TurnUsageRecorder,
) {
    let Some(mut rx) = session.take_detached_turns() else {
        return;
    };
    let source = Arc::new(Process {
        workspace: ctx.workspace_id.clone(),
        chat: chat.to_owned(),
        repo: ctx.repo_id.clone(),
        worktree: ctx.worktree.clone(),
        generation,
        session: Arc::downgrade(session),
        attribution,
    });
    if let Ok(mut live) = w.runtime.follow_ups.lock() {
        live.insert(chat.to_owned(), source.clone());
    }
    super::wake::watch(w, &source, session);
    let w = w.clone();
    backend::spawn_detached(async move {
        let mut turn = None;
        while let Some(signal) = rx.recv().await {
            match signal {
                DetachedTurnSignal::Start => {
                    turn = source.start(&w).await;
                }
                DetachedTurnSignal::Event(event) => {
                    if let Some(t) = turn.as_mut() {
                        t.record(event).await;
                    }
                }
                DetachedTurnSignal::End(end) => {
                    if let Some(t) = turn.take() {
                        t.finish(end).await;
                    }
                    if end == DetachedTurnEnd::ProcessExited {
                        break;
                    }
                }
            }
        }
        if let Some(t) = turn {
            t.finish(DetachedTurnEnd::ProcessExited).await;
        }
    });
}

impl Process {
    async fn current(&self, w: &Worker) -> Option<Arc<AgentSession>> {
        let sessions = w.runtime.sessions.lock().await;
        let live = sessions.get(&self.chat)?;
        if live.generation != self.generation
            || !self.session.ptr_eq(&Arc::downgrade(&live.session))
        {
            return None;
        }
        Some(live.session.clone())
    }

    async fn start<'a>(&'a self, w: &'a Worker) -> Option<FollowUp<'a>> {
        // A Result and the next turn can arrive in one read. The previous
        // owner may still be committing its checkpoint. Do not take its slot.
        let turn_id = super::next_turn_id();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let pid = self.current(w).await?.pid();
            if w.runtime
                .try_reserve_turn(
                    &self.workspace,
                    &self.chat,
                    turn_id,
                    super::rt::TurnKind::FollowUp,
                )
                .ok()?
            {
                let guard = TurnOwnerGuard {
                    worker: w,
                    chat_session_id: self.chat.clone(),
                    turn_id,
                };
                self.current(w).await?;
                return Some(FollowUp::begin(self, w, pid, Some(guard)));
            }
            if tokio::time::Instant::now() >= deadline {
                // A new send may already be waiting on this CLI. Keep
                // recording until handoff, without replacing the new owner.
                return Some(FollowUp::begin(self, w, pid, None));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

impl Process {
    pub(in crate::backend) async fn is_current(&self, w: &Worker) -> bool {
        self.current(w).await.is_some()
    }

    pub(super) fn chat(&self) -> &str {
        &self.chat
    }

    /// Run a turn Claudette starts itself on this process, once the chat is
    /// idle. `shown` stores the prompt as a message.
    pub(in crate::backend) async fn prompt(&self, w: &Worker, text: String, shown: bool) {
        let turn_id = super::next_turn_id();
        let pid = loop {
            let Some(session) = self.current(w).await else {
                return;
            };
            let kind = super::rt::TurnKind::FollowUp;
            match w
                .runtime
                .try_reserve_turn(&self.workspace, &self.chat, turn_id, kind)
            {
                Ok(true) => break session.pid(),
                Ok(false) => tokio::time::sleep(Duration::from_millis(500)).await,
                Err(_) => return,
            }
        };
        let guard = TurnOwnerGuard {
            worker: w,
            chat_session_id: self.chat.clone(),
            turn_id,
        };
        let Some(session) = self.current(w).await else {
            return;
        };
        let mut turn = FollowUp::begin(self, w, pid, Some(guard));
        turn.awaiting_opener = false;
        if shown {
            match save_remote_prompt(w, self, text.clone()).await {
                Ok(msg) => turn.remote_prompt = Some(recording::anchor(w, &msg)),
                Err(error) => {
                    tracing::warn!(target: "claudette::egui", %error, "could not save a background prompt")
                }
            }
        }
        let id = uuid::Uuid::new_v4().to_string();
        let sent = session.send_turn_with_uuid(&text, &[], &id).await;
        drop(session);
        let mut end = DetachedTurnEnd::ProcessExited;
        match sent {
            Ok(mut handle) => {
                while let Some(event) = handle.event_rx.recv().await {
                    let done = matches!(event, AgentEvent::Stream(StreamEvent::Result { .. }));
                    turn.record(event).await;
                    if done {
                        end = DetachedTurnEnd::Completed;
                        break;
                    }
                }
            }
            Err(error) => {
                tracing::warn!(target: "claudette::egui", %error, "could not deliver a background prompt")
            }
        }
        turn.finish(end).await;
    }
}

struct FollowUp<'a> {
    source: &'a Process,
    w: &'a Worker,
    owner: Option<TurnOwnerGuard<'a>>,
    recording: recording::Recording,
    attribution: TurnUsageRecorder,
    observer: TurnObserver,
    result: Option<AgentEvent>,
    awaiting_opener: bool,
    remote_prompt: Option<recording::TurnAnchorGuard<'a>>,
}

impl<'a> FollowUp<'a> {
    fn begin(
        source: &'a Process,
        w: &'a Worker,
        pid: u32,
        owner: Option<TurnOwnerGuard<'a>>,
    ) -> Self {
        if let Some(guard) = &owner {
            if let Ok(mut running) = w.running.lock() {
                running.insert(source.chat.clone(), pid);
            }
            if let Some(session) = source.session.upgrade() {
                backend::subagents::watch_processes(w, &source.chat, &session);
            }
            w.emitter.emit(Event::TurnStarted {
                workspace_id: source.workspace.clone(),
                chat_session_id: source.chat.clone(),
                pid,
                turn_id: guard.turn_id,
            });
            w.emitter.emit(Event::Turn {
                chat_session_id: source.chat.clone(),
                update: TurnUpdate::Started {
                    pid,
                    harness: "Claude Code",
                },
            });
        }
        Self {
            source,
            w,
            recording: recording::Recording::for_follow_up(owner.is_some(), &source.repo),
            owner,
            attribution: source.attribution.clone(),
            observer: TurnObserver::for_session(&source.chat),
            result: None,
            awaiting_opener: true,
            remote_prompt: None,
        }
    }

    async fn record(&mut self, event: AgentEvent) {
        let p = self.source;
        let w = self.w;
        if let Some(text) = remote_opener(&event, &mut self.awaiting_opener) {
            match save_remote_prompt(w, p, text).await {
                Ok(msg) if self.owner.is_some() => {
                    self.remote_prompt = Some(recording::anchor(w, &msg))
                }
                Ok(_) => {}
                Err(e) => w.emitter.toast(
                    super::ToastKind::Error,
                    format!("Could not save remote prompt: {e}"),
                ),
            }
        }
        self.observer.observe(&event);
        if self.owner.is_some() && !matches!(event, AgentEvent::Stream(StreamEvent::Result { .. }))
        {
            bus::agent_stream(&p.workspace, &p.chat, &event);
        }
        let Some(event) = self
            .recording
            .observe(w, &p.workspace, &p.chat, &mut self.attribution, event)
            .await
        else {
            return;
        };
        match event {
            AgentEvent::Stream(StreamEvent::Result { .. }) => self.result = Some(event),
            AgentEvent::Stream(ref ev @ StreamEvent::ControlRequest { .. }) => {
                let allowed = super::always_allowed(w, &p.repo).await;
                if let Some(session) = p.current(w).await {
                    super::route_control(w, &p.chat, &session, ev, &allowed, None).await;
                }
            }
            _ => {}
        }
    }

    async fn finish(mut self, end: DetachedTurnEnd) {
        let p = self.source;
        let w = self.w;
        // Handed off, the turn goes on in the new prompt's loop.
        if end != DetachedTurnEnd::HandedOff {
            let gone = end == DetachedTurnEnd::ProcessExited;
            self.observer.finish_review(w, gone);
        }
        let recording::Recorded {
            last_assistant_id,
            pending_usage,
            last_context,
            tools,
            assistant_ordinal,
            compacted,
            ..
        } = self.recording.finish();
        let anchor = self.remote_prompt.as_ref().map(|a| {
            last_assistant_id
                .clone()
                .unwrap_or_else(|| a.msg_id.clone())
        });
        drop(self.remote_prompt);
        let outcome = match self.result.as_ref() {
            Some(AgentEvent::Stream(StreamEvent::Result {
                total_cost_usd,
                duration_ms,
                usage: tokens,
                subtype,
                is_error,
                result,
                ..
            })) => {
                let error = (is_error.unwrap_or(false) || subtype.starts_with("error"))
                    .then(|| result.clone().unwrap_or_else(|| subtype.clone()));
                (*total_cost_usd, *duration_ms, tokens.clone(), error)
            }
            _ if end == DetachedTurnEnd::HandedOff => (None, None, None, None),
            _ => (None, None, None, Some("Agent was stopped".into())),
        };
        if let Some(id) = last_assistant_id {
            let (cost, duration, tokens, _) = &outcome;
            let (cost, duration, tokens) = (*cost, *duration, tokens.clone());
            if let Err(e) = with_db(w, move |db| {
                if let Some(u) = tokens {
                    usage::fill_missing(db, &id, &u).map_err(|e| e.to_string())?;
                }
                if let Some(c) = cost {
                    db.update_chat_message_cost(&id, c, duration.unwrap_or(0))
                        .map_err(|e| e.to_string())?;
                }
                Ok(())
            })
            .await
            {
                tracing::warn!(target:"claudette::egui",error=%e,"failed to save follow-up message usage");
            }
        }
        if let Some(anchor) = anchor
            && end == DetachedTurnEnd::Completed
            && let Some(cp) =
                recording::checkpoint(w, &p.workspace, &p.chat, &anchor, &p.worktree).await
            && !tools.is_empty()
        {
            let progress = w
                .runtime
                .sessions
                .lock()
                .await
                .get(&p.chat)
                .filter(|live| live.generation == p.generation)
                .map(|live| (live.progress.clone(), live.sig.model.clone()));
            if let Some((store, model)) = progress
                && let Err(e) = store
                    .save(
                        w,
                        &p.chat,
                        cp.id,
                        assistant_ordinal.max(1),
                        tools,
                        p.worktree.clone(),
                        model,
                    )
                    .await
            {
                tracing::warn!(target:"claudette::egui",error=%e,"failed to record remote tool activities");
            }
        }
        if self.owner.is_some()
            && let Some(event) = self.result
        {
            bus::agent_stream(&p.workspace, &p.chat, &event);
        }
        if let Some(write) = pending_usage
            && let Err(e) = with_db(w, move |db| write.write(db).map_err(|e| e.to_string())).await
        {
            tracing::warn!(target:"claudette::egui",error=%e,"failed to record follow-up usage");
        }
        if let Some(owner) = self.owner {
            if end != DetachedTurnEnd::HandedOff {
                let ids = w.runtime.drain_turn_prompts(&p.chat);
                backend::mcp_bridge::resolved(w, &p.chat, ids);
            }
            w.emitter.emit(Event::Turn {
                chat_session_id: p.chat.clone(),
                update: recording::finished(owner.turn_id, outcome, last_context, compacted),
            });
            drop(owner);
            if end != DetachedTurnEnd::HandedOff {
                self.observer.finish(w, &p.chat);
            }
        }
    }
}

/// TurnOwnership sends a real user opener here only for an opted-in
/// external turn. Never count later tool results, synthetic wakes, or
/// concurrent background subagents as additional user prompts.
fn remote_opener(event: &AgentEvent, waiting: &mut bool) -> Option<String> {
    use claudette::agent::{UserContentBlock, UserMessageContent};
    let AgentEvent::Stream(stream) = event else {
        return None;
    };
    if !*waiting || stream.is_subagent_message() {
        return None;
    }
    match stream {
        StreamEvent::User {
            message,
            is_synthetic,
            ..
        } => {
            *waiting = false;
            if *is_synthetic
                || claudette::agent::detached_turn::is_task_notification(&message.content)
            {
                return None;
            }
            let text = match &message.content {
                UserMessageContent::Text(text) => text.clone(),
                UserMessageContent::Blocks(blocks) => blocks
                    .iter()
                    .filter_map(|b| match b {
                        UserContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            (!text.trim().is_empty()).then_some(text)
        }
        StreamEvent::Assistant { .. } | StreamEvent::Stream { .. } => {
            *waiting = false;
            None
        }
        _ => None,
    }
}

async fn save_remote_prompt(
    w: &Worker,
    p: &Process,
    text: String,
) -> Result<claudette::model::ChatMessage, String> {
    let msg = recording::prompt(&p.workspace, &p.chat, text, None, None);
    let row = msg.clone();
    let (session_id, turns) = with_db(w, move |db| {
        let chat = &row.chat_session_id;
        let session = db
            .get_chat_session(chat)
            .map_err(|e| e.to_string())?
            .filter(|s| {
                s.workspace_id == row.workspace_id
                    && s.status == claudette::model::SessionStatus::Active
            })
            .ok_or("Chat no longer active")?;
        let sid = session.session_id.ok_or("No running Claude session")?;
        let turns = session.turn_count.saturating_add(1);
        db.in_transaction(|db| {
            db.insert_chat_message(&row)?;
            db.save_chat_session_state(chat, &sid, turns)?;
            db.update_agent_session_turn(&sid, turns)
        })
        .map_err(|e| e.to_string())?;
        Ok((sid, turns))
    })
    .await?;
    w.emitter.emit(Event::UserMessagePersisted {
        msg: msg.clone(),
        attachments: vec![],
        steering: false,
    });
    w.emitter.emit(Event::SessionAdvanced {
        chat_session_id: p.chat.clone(),
        session_id,
        turns,
    });
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    use claudette::agent::parse_stream_line;
    use claudette::agent_backend::AgentBackendRuntimeHarness;
    use claudette::usage::turn_attribution::TurnAttributionContext;

    #[tokio::test]
    async fn follow_up_racing_the_queue_preserves_the_next_prompt_and_its_caller() {
        let dir = tempfile::tempdir().unwrap();
        let (emitter, events) = backend::Emitter::test_pair();
        let w = Worker {
            db_path: dir.path().join("app.db"),
            emitter,
            running: Default::default(),
            runtime: Default::default(),
        };
        assert!(
            w.runtime
                .try_reserve_turn("w", "cs", 55, super::super::rt::TurnKind::FollowUp)
                .unwrap()
        );
        let cli = super::super::CliSend {
            message_id: Some("from-cli".into()),
            mentioned_files: vec!["README.md".into()],
            ..Default::default()
        };
        super::super::send_message(
            &w,
            "w".into(),
            "cs".into(),
            "next turn".into(),
            Default::default(),
            Vec::new(),
            true,
            cli.clone(),
            Some(8),
        )
        .await;
        assert!(w.runtime.owns_turn("cs", 55));
        let emitted = events.try_iter().collect::<Vec<_>>();
        assert!(
            matches!(emitted.as_slice(),[Event::SendDeferred{chat_session_id,send}] if chat_session_id=="cs"&&send.prompt=="next turn"&&send.queue_id==Some(8)&&send.from_agent&&send.cli==cli)
        );
        assert!(
            !emitted.iter().any(|e| matches!(
                e,
                Event::Turn {
                    update: TurnUpdate::Finished { .. },
                    ..
                }
            )),
            "A busy session must not drop queued input or finish a different turn"
        );
    }

    #[tokio::test]
    async fn remote_control_records_one_prompt_one_answer_and_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        let tree = dir.path().join("tree");
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join("notes.md"), "isolated").unwrap();
        let db = claudette::db::Database::open(&db_path).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        let cs = db.create_chat_session("w").unwrap().id;
        db.save_chat_session_state(&cs, "sid", 3).unwrap();
        let (emitter, rx) = backend::Emitter::test_pair();
        let w = Worker {
            db_path,
            emitter,
            running: Default::default(),
            runtime: Default::default(),
        };
        let source = Process {
            workspace: "w".into(),
            chat: cs.clone(),
            repo: "r".into(),
            worktree: tree.to_string_lossy().into_owned(),
            generation: 1,
            session: Weak::new(),
            attribution: TurnUsageRecorder::new(TurnAttributionContext {
                workspace_id: "w".into(),
                chat_session_id: cs.clone(),
                repository_id: Some("r".into()),
                backend_id: None,
                backend_kind: None,
                harness: AgentBackendRuntimeHarness::ClaudeCode,
                model: Some("haiku".into()),
                effort: None,
            }),
        };
        let id = super::super::next_turn_id();
        w.runtime.reserve_turn("w", &cs, id).unwrap();
        let guard = TurnOwnerGuard {
            worker: &w,
            chat_session_id: cs.clone(),
            turn_id: id,
        };
        let mut turn = FollowUp::begin(&source, &w, 1, Some(guard));
        assert!(w.runtime.reserve_turn("w", &cs, id + 1).is_err());
        for line in [
            r#"{"type":"system","subtype":"init","session_id":"sid"}"#,
            r#"{"type":"user","message":{"role":"user","content":"hidden"},"parent_tool_use_id":"t"}"#,
            r#"{"type":"user","uuid":"q","message":{"role":"user","content":[{"type":"text","text":"external"},{"type":"text","text":"prompt"}]}}"#,
            r#"{"type":"user","uuid":"q","message":{"role":"user","content":"replay"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"answer"}]}}"#,
            r#"{"type":"result","subtype":"success","duration_ms":88,"total_cost_usd":0.01}"#,
        ] {
            turn.record(AgentEvent::Stream(parse_stream_line(line).unwrap()))
                .await;
        }
        assert!(w.runtime.turn_anchor.lock().unwrap().contains_key(&cs));
        turn.finish(DetachedTurnEnd::Completed).await;
        let rows = db.list_chat_messages_for_session(&cs).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content, "external\nprompt");
        assert_eq!(rows[1].content, "answer");
        assert_eq!(
            db.latest_checkpoint("w").unwrap().unwrap().message_id,
            rows[1].id
        );
        assert_eq!(db.get_chat_session(&cs).unwrap().unwrap().turn_count, 4);
        assert!(!w.runtime.turn_anchor.lock().unwrap().contains_key(&cs));
        assert_eq!(
            rx.try_iter()
                .filter(|e| matches!(e, Event::UserMessagePersisted { .. }))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn immediate_follow_up_emits_one_message_one_usage_row_and_releases_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        let db = claudette::db::Database::open(&db_path).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        let cs = db.create_chat_session("w").unwrap().id;
        let (emitter, rx) = backend::Emitter::test_pair();
        let w = Worker {
            db_path,
            emitter,
            running: Default::default(),
            runtime: Default::default(),
        };
        let source = Process {
            workspace: "w".into(),
            chat: cs.clone(),
            repo: "r".into(),
            worktree: dir.path().to_string_lossy().into_owned(),
            generation: 1,
            session: Weak::new(),
            attribution: TurnUsageRecorder::new(TurnAttributionContext {
                workspace_id: "w".into(),
                chat_session_id: cs.clone(),
                repository_id: Some("r".into()),
                backend_id: None,
                backend_kind: None,
                harness: AgentBackendRuntimeHarness::ClaudeCode,
                model: Some("haiku".into()),
                effort: None,
            }),
        };
        let id = super::super::next_turn_id();
        w.runtime.reserve_turn("w", &cs, id).unwrap();
        let guard = TurnOwnerGuard {
            worker: &w,
            chat_session_id: cs.clone(),
            turn_id: id,
        };
        let mut turn = FollowUp::begin(&source, &w, 1, Some(guard));
        assert!(w.runtime.reserve_turn("w", &cs, id + 1).is_err());
        for raw in [
            r#"{"type":"user","message":{"role":"user","content":"<task-notification>done</task-notification>"}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Background reply"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Background reply"}]}}"#,
            r#"{"type":"result","subtype":"success","usage":{"input_tokens":17,"output_tokens":8},"duration_ms":413,"total_cost_usd":0.23}"#,
        ] {
            turn.record(AgentEvent::Stream(parse_stream_line(raw).unwrap()))
                .await;
        }
        turn.finish(DetachedTurnEnd::Completed).await;
        let rows = db.list_chat_messages_for_session(&cs).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "Background reply");
        assert_eq!(rows[0].duration_ms, Some(413));
        assert_eq!(rows[0].cost_usd, Some(0.23));
        let usage = db
            .list_turn_usage_for_sessions(std::slice::from_ref(&cs))
            .unwrap();
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].message_id, rows[0].id);
        assert_eq!(usage[0].output_tokens, Some(8));
        let events = rx.try_iter().collect::<Vec<_>>();
        assert!(events.iter().any(
            |e| matches!(e,Event::Turn{update:TurnUpdate::TextDelta(t),..} if t=="Background reply")
        ));
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e,
                    Event::Turn {
                        update: TurnUpdate::Finished { error: None, .. },
                        ..
                    }
                ))
                .count(),
            1
        );
        assert!(!w.running.lock().unwrap().contains_key(&cs));
        w.runtime.reserve_turn("w", &cs, id + 1).unwrap();

        // Handoff when a new prompt was accepted before the observer
        // could acquire the slot must leave that prompt live.
        let mut shadow = FollowUp::begin(&source, &w, 1, None);
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"old turn"}}}"#;
        shadow
            .record(AgentEvent::Stream(parse_stream_line(delta).unwrap()))
            .await;
        shadow.finish(DetachedTurnEnd::HandedOff).await;
        assert!(w.runtime.owns_turn(&cs, id + 1));
        assert!(rx.try_iter().next().is_none());
        assert!(w.runtime.reserve_clear("w", &cs, id + 2).is_err());
        assert!(w.runtime.release_turn(&cs, id + 1));
        w.runtime.reserve_clear("w", &cs, id + 2).unwrap();
        assert!(
            w.runtime
                .try_reserve_turn("w", &cs, id + 3, super::super::rt::TurnKind::FollowUp)
                .is_err()
        );
    }
}
