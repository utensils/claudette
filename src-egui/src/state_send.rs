//! Composer submit: local slash commands, queued follow-ups while a turn
//! runs, collapsed-paste expansion, and handing the turn to the backend.

mod ask;
mod shell;
pub(crate) mod slash;

use crate::backend::{CliSend, Command, ComposerAttachment, ToastKind, TurnOptions};
use crate::chat_state::{expand_pasted, prune_pasted};
use crate::state::{AppState, Composer, LiveTurn};

/// Retain just the original user input until the worker commits its
/// message. IPC sends are acknowledged to their caller instead. A queued
/// entry must keep its original caller and id across a refusal.
#[derive(Debug, Clone)]
pub(crate) enum PendingSend {
    Draft {
        text: String,
        /// Only expanded prompt commands need a distinct retry body.
        expanded_command: Option<String>,
        pasted: Vec<crate::chat_state::PastedBlock>,
        refs: Vec<crate::doc_refs::MessageRef>,
        attachments: Vec<ComposerAttachment>,
        options: TurnOptions,
    },
    Queued(crate::chat_state::QueuedPrompt),
}

impl PendingSend {
    pub(crate) fn restore(self, s: &mut AppState, cs: &str) {
        match self {
            Self::Queued(item) => s.composer(cs).queue.items.push_front(item),
            Self::Draft {
                text,
                expanded_command,
                pasted,
                refs,
                attachments,
                options,
            } => {
                let new_refs = s.documents.refs.get(cs).is_some_and(|r| !r.is_empty());
                let composer = s.composer(cs);
                if new_refs && !refs.is_empty()
                    || !composer.text.is_empty()
                    || !composer.attachments.is_empty()
                    || composer.options != options
                {
                    // A second draft took its place. Keep both, and let the
                    // user decide which to send first.
                    let prompt = expanded_command.unwrap_or_else(|| {
                        crate::doc_refs::compose_message_with_refs(
                            &expand_pasted(text.trim(), &pasted),
                            &refs,
                        )
                    });
                    let (options, cli) = outgoing(composer, options, &prompt);
                    let queue = &mut composer.queue;
                    let id = queue.push_with(prompt, options, attachments, false, cli);
                    queue.promote(id);
                } else {
                    composer.text = text;
                    composer.pasted = pasted;
                    composer.attachments = attachments;
                    if !refs.is_empty() {
                        s.documents.refs.insert(cs.to_owned(), refs);
                    }
                    s.agents.restored_draft = Some(cs.to_owned());
                }
            }
        }
    }
}

/// What the words of a prompt add to its send: `ultrathink` and `@` files.
fn outgoing(composer: &Composer, mut options: TurnOptions, prompt: &str) -> (TurnOptions, CliSend) {
    options.effort = crate::chat_state::input::effort(prompt, options.effort);
    let cli = CliSend {
        mentioned_files: composer.input.mentions_in(prompt),
        ..CliSend::default()
    };
    (options, cli)
}

impl AppState {
    /// Enter / the send button. Returns whether the draft was consumed.
    pub fn start_turn(&mut self, workspace_id: &str, chat_session_id: &str) -> bool {
        self.submit(workspace_id, chat_session_id, false)
    }

    pub fn can_steer(&self, cs: &str) -> bool {
        self.live
            .get(cs)
            .is_some_and(|l| !l.stopping && l.turn_id.is_some())
            && matches!(self.agents.harness.get(cs), Some(&"Claude Code" | &"Codex"))
    }

    pub fn submit(&mut self, workspace_id: &str, chat_session_id: &str, immediate: bool) -> bool {
        if let Some(ran) = shell::submit(self, workspace_id, chat_session_id) {
            return ran;
        }
        if self.is_archived(workspace_id)
            || self.settings_ui.agents.accounts.switching(workspace_id)
            || (self.environment.preparing(workspace_id) && !self.session_running(chat_session_id))
        {
            return false;
        }
        let has_refs = self
            .documents
            .refs
            .get(chat_session_id)
            .is_some_and(|r| !r.is_empty());
        let composer = self.composer(chat_session_id);
        let raw = composer.text.trim().to_string();
        if raw.is_empty() && composer.attachments.is_empty() && !has_refs {
            if immediate
                && let Some(id) = composer.queue.items.front().map(|q| q.id)
                && self.can_steer(chat_session_id)
            {
                self.send_queued(chat_session_id, id);
            }
            return false;
        }
        // Pills never go out with a command.
        let held = has_refs && slash::is_command(self, workspace_id, chat_session_id, &raw);
        if held {
            self.documents.hold(chat_session_id);
        } else {
            self.documents.held.remove(chat_session_id);
        }
        let command = match slash::dispatch(self, workspace_id, chat_session_id, &raw) {
            slash::Dispatch::Handled => {
                let c = self.composer(chat_session_id);
                c.text.clear();
                c.pasted.clear();
                c.slash = Default::default();
                return true;
            }
            slash::Dispatch::Pass => None,
            slash::Dispatch::Prompt(prompt) => Some(prompt),
        };
        let composer = self.composer(chat_session_id);
        prune_pasted(&composer.text, &mut composer.pasted);
        let prompt = expand_pasted(command.as_ref().unwrap_or(&raw), &composer.pasted);
        // Document and choice pills travel in the text, after what was typed
        // and are cleared like the draft.
        let refs = if held {
            Vec::new()
        } else {
            let refs = &mut self.documents.refs;
            refs.remove(chat_session_id).unwrap_or_default()
        };
        let prompt = crate::doc_refs::compose_message_with_refs(&prompt, &refs);
        let composer = self.composer(chat_session_id);
        composer.input.sent();
        let chosen = composer.options.clone();
        let (options, cli) = outgoing(composer, chosen.clone(), &prompt);
        let attachments = std::mem::take(&mut composer.attachments);
        let text = std::mem::take(&mut composer.text);
        let pasted = std::mem::take(&mut composer.pasted);
        composer.slash = Default::default();
        let busy = self.session_running(chat_session_id)
            || self.agents.prompts.contains_key(chat_session_id);
        if busy {
            let id = self.composer(chat_session_id).queue.push_with(
                prompt,
                options,
                attachments,
                false,
                cli,
            );
            if immediate && self.can_steer(chat_session_id) {
                self.send_queued(chat_session_id, id);
            }
            return true;
        }
        self.composer(chat_session_id).queue.paused = false;
        let pending = PendingSend::Draft {
            text,
            expanded_command: command.map(|_| prompt.clone()),
            pasted,
            refs,
            options: chosen,
            attachments: attachments.clone(),
        };
        if !self.dispatch_with(
            workspace_id,
            chat_session_id,
            prompt,
            options,
            attachments,
            false,
            cli,
            None,
        ) {
            pending.restore(self, chat_session_id);
            return false;
        }
        if let Some(live) = self.live.get_mut(chat_session_id) {
            live.pending_send = Some(Box::new(pending));
        }
        true
    }

    /// Register the live turn and hand it to the backend (the owner's send).
    pub fn dispatch(
        &mut self,
        workspace_id: &str,
        chat_session_id: &str,
        prompt: String,
        options: TurnOptions,
        attachments: Vec<ComposerAttachment>,
    ) -> bool {
        let cli = CliSend::default();
        self.dispatch_with(
            workspace_id,
            chat_session_id,
            prompt,
            options,
            attachments,
            false,
            cli,
            None,
        )
    }

    /// [`Self::dispatch`] with explicit provenance (`from_agent`: an agent
    /// shell's IPC send) and the CLI's `message_id` / `mentioned_files`.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_with(
        &mut self,
        workspace_id: &str,
        chat_session_id: &str,
        prompt: String,
        options: TurnOptions,
        attachments: Vec<ComposerAttachment>,
        from_agent: bool,
        cli: CliSend,
        queue_id: Option<u64>,
    ) -> bool {
        if self.live.contains_key(chat_session_id)
            || crate::remote_state::holds_send(self, chat_session_id)
        {
            return false;
        }
        let prompt = if prompt.trim().is_empty() && !attachments.is_empty() {
            "See the attached files.".to_string()
        } else {
            prompt
        };
        self.failed_turns.remove(chat_session_id);
        self.live.insert(
            chat_session_id.to_string(),
            LiveTurn::new(workspace_id.to_string()),
        );
        self.send(Command::SendMessage {
            workspace_id: workspace_id.to_string(),
            chat_session_id: chat_session_id.to_string(),
            prompt,
            options,
            attachments,
            from_agent,
            cli,
            queue_id,
        });
        true
    }

    /// `Event::TurnStarted`: a turn the backend started (the scheduler's,
    /// a factory's, or one already dispatched here) is live, so Stop, the
    /// quit / archive / delete guards, the tray count and rollback see it.
    pub fn on_turn_started(
        &mut self,
        workspace_id: String,
        chat_session_id: String,
        pid: u32,
        turn_id: u64,
    ) {
        self.failed_turns.remove(&chat_session_id);
        self.unseen_done.remove(&workspace_id);
        let live = self
            .live
            .entry(chat_session_id)
            .or_insert_with(|| LiveTurn::new(workspace_id));
        live.pending_send = None;
        live.pid = Some(pid);
        live.turn_id = Some(turn_id);
    }

    /// Steer does not interrupt the running process. On failure the original
    /// queue position, attachments and caller identity are unchanged.
    pub fn send_queued(&mut self, cs: &str, id: u64) {
        if !self.session_running(cs) {
            let queue = &mut self.composer(cs).queue;
            if queue.steering.is_some()
                || queue.editing.is_some()
                || !queue.items.iter().any(|q| q.id == id)
            {
                return;
            }
            queue.promote(id);
            queue.paused = false;
            self.dispatch_queued(cs);
            return;
        }
        if crate::backend::remote::ids::is_remote(cs) {
            return crate::remote_state::refuse(self, "steer_remote_unsupported");
        }
        if !self.can_steer(cs) {
            return;
        }
        let Some(turn) = self.live.get(cs).and_then(|l| l.turn_id) else {
            return;
        };
        let q = &mut self.composer(cs).queue;
        if q.steering.is_some() || q.editing.is_some() {
            return;
        }
        let Some(item) = q.items.iter().find(|e| e.id == id && !e.from_agent) else {
            return;
        };
        q.steering = Some(id);
        let request = crate::backend::steer::Request {
            cli: item.cli.clone(),
            prompt: item.text.clone(),
            attachments: item.attachments.clone(),
            turn: Some(turn),
        };
        self.send(Command::Steer {
            chat_session_id: cs.to_owned(),
            id,
            request: Box::new(request),
        });
    }

    pub fn finish_steer(&mut self, cs: &str, id: u64, result: Result<(), String>) {
        let Some(c) = self.composers.get_mut(cs) else {
            return;
        };
        if c.queue.steering != Some(id) {
            return;
        }
        c.queue.steering = None;
        match result {
            Ok(()) => {
                c.queue.remove(id);
            }
            Err(e) => {
                self.toasts.push(
                    ToastKind::Error,
                    format!("Could not steer. Message kept in queue. {e}"),
                );
            }
        }
        self.dispatch_queued(cs);
    }

    /// A self-started reply can arrive between dispatch and the backend
    /// taking the slot. Its start may already have replaced the optimistic
    /// live entry, so the worker returns the original input in full.
    pub(crate) fn defer_send(&mut self, cs: &str, send: crate::backend::turn::DeferredSend) {
        if self.live.get(cs).is_some_and(|l| {
            l.turn_id.is_none()
                && match l.pending_send.as_deref() {
                    Some(PendingSend::Queued(item)) => Some(item.id) == send.queue_id,
                    _ => send.queue_id.is_none(),
                }
        }) {
            self.live.remove(cs);
        }
        let queue = &mut self.composer(cs).queue;
        if let Some(id) = send.queue_id {
            queue.items.push_front(crate::chat_state::QueuedPrompt {
                id,
                text: send.prompt,
                options: send.options,
                attachments: send.attachments,
                from_agent: send.from_agent,
                cli: send.cli,
            });
        } else {
            let id = queue.push_with(
                send.prompt,
                send.options,
                send.attachments,
                send.from_agent,
                send.cli,
            );
            queue.promote(id);
        }
        // Either the slot owner is still live (its Finished will flush)
        // or it has already finished and this input can run immediately.
        self.dispatch_queued(cs);
    }

    /// Send the next queued follow-up once the session is idle and nothing
    /// is waiting on the user.
    pub fn dispatch_queued(&mut self, chat_session_id: &str) {
        // A resume holds the slot without a local turn. Its status event
        // retries the queue once, avoiding a send/defer loop during spawn.
        if self
            .agents
            .remote_controls
            .get(chat_session_id)
            .is_some_and(|status| status.mode == crate::chat_state::remote_control::Mode::Starting)
        {
            return;
        }
        if self
            .composers
            .get(chat_session_id)
            .is_none_or(|c| c.queue.is_empty())
        {
            return;
        }
        let running = self.session_running(chat_session_id);
        let pending = self.agents.prompts.contains_key(chat_session_id);
        let Some(ws) = self
            .workspace_of_session(chat_session_id)
            .map(|w| w.id.clone())
        else {
            return;
        };
        if self.environment.preparing(&ws) {
            return;
        }
        let Some(next) = self
            .composers
            .get_mut(chat_session_id)
            .and_then(|c| c.queue.next_ready(running, pending))
        else {
            return;
        };
        if self.dispatch_with(
            &ws,
            chat_session_id,
            next.text.clone(),
            next.options.clone(),
            next.attachments.clone(),
            next.from_agent,
            next.cli.clone(),
            Some(next.id),
        ) && let Some(live) = self.live.get_mut(chat_session_id)
        {
            live.pending_send = Some(Box::new(PendingSend::Queued(next)));
        } else {
            self.composer(chat_session_id).queue.items.push_front(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::backend::{Command, Event, PromptInfo, PromptKind, TurnUpdate};
    use crate::state::AppState;

    fn setup() -> AppState {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("ws"));
        let session = crate::state::tests_support::session("cs", "ws");
        s.sessions.insert("ws".into(), vec![session]);
        s
    }

    /// A scheduler / factory turn the UI never dispatched becomes live on
    /// `TurnStarted`, so Stop, the Quit guard and the tray see it, and its
    /// `Finished` clears it again.
    #[test]
    fn backend_started_turns_are_tracked_until_they_finish() {
        let mut s = setup();
        assert!(crate::guards::quit_confirm(&s).is_none());
        s.apply_event(Event::TurnStarted {
            workspace_id: "ws".into(),
            chat_session_id: "cs".into(),
            pid: 42,
            turn_id: 1,
        });
        assert_eq!(s.live["cs"].pid, Some(42));
        assert!(s.session_running("cs"));
        assert!(crate::guards::quit_confirm(&s).is_some(), "Quit asks first");
        // A newer turn takes over; a stale Finished from turn 1 must NOT
        // remove turn 2 from `s.live`.
        s.apply_event(Event::TurnStarted {
            workspace_id: "ws".into(),
            chat_session_id: "cs".into(),
            pid: 43,
            turn_id: 2,
        });
        assert_eq!(s.live.len(), 1);
        assert_eq!(s.live["cs"].pid, Some(43));
        s.apply_event(Event::Turn {
            chat_session_id: "cs".into(),
            update: TurnUpdate::Finished {
                turn_id: Some(1),
                cost_usd: None,
                duration_ms: None,
                input_tokens: None,
                output_tokens: None,
                context_tokens: None,
                error: None,
            },
        });
        assert!(
            s.live.contains_key("cs"),
            "stale Finished must not remove newer live turn"
        );
        s.apply_event(Event::Turn {
            chat_session_id: "cs".into(),
            update: TurnUpdate::Finished {
                turn_id: Some(2),
                cost_usd: None,
                duration_ms: None,
                input_tokens: None,
                output_tokens: None,
                context_tokens: None,
                error: None,
            },
        });
        assert!(!s.live.contains_key("cs"));
    }

    #[test]
    fn competing_follow_up_keeps_the_queue_in_order_through_stop_and_restart() {
        for stopped in [false, true] {
            let mut s = setup();
            let file = attachment();
            let cli = crate::backend::CliSend {
                message_id: Some("from-cli".into()),
                mentioned_files: vec!["main.rs".into()],
                ..Default::default()
            };
            let queue = &mut s.composer("cs").queue;
            let id = queue.push_with(
                "check".into(),
                Default::default(),
                vec![file.clone()],
                true,
                cli.clone(),
            );
            queue.push("then finish".into(), Default::default(), Vec::new());
            let original = queue.items.clone();
            s.dispatch_queued("cs");
            s.outbox.clear();
            s.on_turn_started("ws".into(), "cs".into(), 7, 22);
            s.apply_event(Event::SendDeferred {
                chat_session_id: "cs".into(),
                send: Box::new(crate::backend::turn::DeferredSend {
                    queue_id: Some(id),
                    prompt: "check".into(),
                    options: Default::default(),
                    attachments: vec![file.clone()],
                    from_agent: true,
                    cli: cli.clone(),
                }),
            });
            assert_eq!(s.live["cs"].turn_id, Some(22));
            assert_eq!(s.composers["cs"].queue.items, original);
            assert!(sends(&s).is_empty());
            if stopped {
                s.live.get_mut("cs").unwrap().stopping = true;
                complete(&mut s, Some("Agent was stopped".into()));
                assert!(sends(&s).is_empty());
                assert!(s.composers["cs"].queue.paused);
                s.send_queued("cs", id);
            } else {
                finish(&mut s);
            }
            assert_eq!(sends(&s), ["check"]);
            assert!(s.outbox.iter().any(|c|matches!(c,Command::SendMessage{queue_id:Some(q),from_agent:true,cli:sent,attachments,..} if *q==id&&*sent==cli&&*attachments==[file.clone()])));
            s.on_turn_started("ws".into(), "cs".into(), 7, 23);
            finish(&mut s);
            assert_eq!(sends(&s), ["check", "then finish"]);
        }
    }

    #[test]
    fn queued_agent_sends_keep_their_provenance() {
        let mut s = setup();
        s.live
            .insert("cs".into(), crate::state::LiveTurn::new("ws".into()));
        let cli = crate::backend::CliSend {
            message_id: Some("m".into()),
            mentioned_files: vec!["a.rs".into()],
            ..Default::default()
        };
        s.composer("cs").queue.push_with(
            "next".into(),
            Default::default(),
            Vec::new(),
            true,
            cli.clone(),
        );
        s.live.clear();
        s.outbox.clear();
        s.dispatch_queued("cs");
        assert!(s.outbox.iter().any(|c| matches!(
            c,
            Command::SendMessage { prompt, from_agent: true, cli: sent, .. }
                if prompt == "next" && *sent == cli
        )));
    }

    fn sends(s: &AppState) -> Vec<String> {
        s.outbox
            .iter()
            .filter_map(|c| match c {
                Command::SendMessage { prompt, .. } => Some(prompt.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn usage_and_release_links_are_local_and_target_the_release_pages() {
        for (command, target, show_usage) in [
            ("/extra-usage", "https://claude.ai/settings/usage", true),
            (
                "/release-notes",
                "https://github.com/utensils/claudette/releases",
                false,
            ),
        ] {
            let mut s = setup();
            s.composer("cs").text = command.into();
            assert!(s.start_turn("ws", "cs"));
            assert!(sends(&s).is_empty());
            assert!(
                s.actions
                    .iter()
                    .any(|a| matches!(a,crate::state::Action::OpenUrl(url) if url==target)),
                "{command}"
            );
            assert_eq!(
                s.actions
                    .iter()
                    .any(|a| matches!(a, crate::state::Action::OpenUsage)),
                show_usage
            );
        }
    }

    #[test]
    fn local_slash_actions_never_start_a_paid_provider_turn() {
        for command in [
            "/usage",
            "/configure usage",
            "/about",
            "/help",
            "/status",
            "/config appearance",
            "/model haiku",
            "/allowed-tools standard",
            "/model",
            "/permissions",
            "/permissions invalid",
            "/compact bogus",
            "/login unexpected",
            "/plan open",
            "/plan off",
            "/plan unsupported",
            "/clear invalid",
        ] {
            let mut s = setup();
            s.composer("cs").text = command.to_owned();
            assert!(s.start_turn("ws", "cs"), "{command}");
            assert!(sends(&s).is_empty(), "{command}");
            assert!(!s.session_running("cs"));
        }
    }

    #[test]
    fn slash_plan_on_and_off_are_idempotent_and_invalid_input_is_harmless() {
        let mut s = setup();
        for (args, state) in [
            ("on", true),
            ("ON", true),
            ("misspelled", true),
            ("open", true),
            ("off", false),
            ("off", false),
            ("toggle", true),
        ] {
            s.composer("cs").text = format!("/pLaN {args}");
            assert!(s.start_turn("ws", "cs"));
            assert_eq!(s.composer("cs").options.plan_mode, state, "{args}");
            assert!(sends(&s).is_empty());
        }
    }

    #[test]
    fn slash_routes_and_provider_choices_use_the_current_chat() {
        let mut s = setup();
        for line in [
            "/MoDel Haiku",
            "/allowed-tools readonly",
            "/configure usage",
        ] {
            s.composer("cs").text = line.into();
            assert!(s.start_turn("ws", "cs"));
        }
        assert_eq!(s.settings["model:cs"], "haiku");
        assert_eq!(s.composers["cs"].options.permission_level, "readonly");
        assert_eq!(s.settings["permission_level:cs"], "readonly");
        assert!(
            s.actions
                .iter()
                .any(|a| matches!(a, crate::state::Action::OpenUsage))
        );
        assert!(sends(&s).is_empty());
    }

    fn attachment() -> crate::backend::ComposerAttachment {
        crate::backend::ComposerAttachment {
            preview_id: uuid::Uuid::new_v4(),
            filename: "note.txt".into(),
            media_type: "text/plain".into(),
            data: std::sync::Arc::new(b"hello".to_vec()),
            text: Some("hello".into()),
        }
    }

    #[test]
    fn queued_review_retries_the_complete_prompt_without_replacing_a_newer_draft() {
        let mut s = setup();
        s.composer("cs").text = "/review ticket-884".into();
        assert!(s.start_turn("ws", "cs"));
        let before = sends(&s)[0].to_owned();
        assert!(before.len() > 100 && before.contains("ticket-884"));
        s.composer("cs").text = "newer".into();
        complete(&mut s, Some("blocked".into()));
        let c = &s.composers["cs"];
        assert_eq!(c.text, "newer");
        assert!(c.queue.paused);
        assert_eq!(c.queue.items[0].text, before);
    }

    #[test]
    fn a_prompt_sends_its_files_and_raised_effort_and_comes_back_as_written() {
        let mut s = setup();
        let c = s.composer("cs");
        c.text = "ultrathink @a.rs".into();
        c.options.effort = Some("low".into());
        for path in ["a.rs", "gone.rs"] {
            c.input.mention(path.into());
        }
        assert!(s.submit("ws", "cs", false));
        let Some(Command::SendMessage { options, cli, .. }) = s.outbox.last() else {
            panic!("no send");
        };
        assert_eq!(options.effort.as_deref(), Some("high"));
        assert_eq!(cli.mentioned_files, ["a.rs"]);
        let live = s.live.remove("cs").unwrap();
        live.pending_send.unwrap().restore(&mut s, "cs");
        let c = &s.composers["cs"];
        assert_eq!(c.text, "ultrathink @a.rs");
        assert_eq!(c.options.effort.as_deref(), Some("low"));
    }

    #[test]
    fn pills_wait_while_a_command_goes_out() {
        let mut s = setup();
        let doc = crate::doc_refs::DocRef {
            document_id: "d".into(),
            title: "Doc".into(),
            version: 1,
            quote: None,
        };
        let doc = crate::doc_refs::MessageRef::Doc(doc);
        s.documents.refs.insert("cs".into(), vec![doc]);
        s.composer("cs").text = "/version".into();
        assert!(s.submit("ws", "cs", false));
        assert!(s.composers["cs"].text.is_empty() && s.live.is_empty());
        assert_eq!(s.documents.refs["cs"].len(), 1);
        assert_eq!(s.documents.held["cs"], s.documents.refs["cs"]);
        s.composer("cs").text = "and now this".into();
        assert!(s.submit("ws", "cs", false));
        assert!(!s.documents.held.contains_key("cs"));
    }

    #[test]
    fn rejected_prompt_restores_the_exact_unsaved_draft() {
        let mut s = setup();
        let block = crate::chat_state::PastedBlock::new(
            2,
            "first
second"
                .into(),
        );
        let text = format!("  check {}  ", block.marker());
        let files = vec![attachment()];
        let doc = crate::doc_refs::MessageRef::Doc(crate::doc_refs::DocRef {
            document_id: "d".into(),
            title: "Notes".into(),
            version: 2,
            quote: None,
        });
        s.documents.refs.insert("cs".into(), vec![doc.clone()]);
        let c = s.composer("cs");
        c.text = text.clone();
        c.pasted.push(block.clone());
        c.attachments = files.clone();
        assert!(s.start_turn("ws", "cs"));
        assert!(s.composers["cs"].text.is_empty());
        complete(&mut s, Some("Waiting for shell".into()));
        let c = &s.composers["cs"];
        assert_eq!(c.text, text);
        assert_eq!(c.attachments, files);
        assert_eq!(c.pasted, vec![block]);
        assert_eq!(s.documents.refs["cs"], vec![doc]);
        assert!(c.queue.is_empty());
        assert!(s.start_turn("ws", "cs"));
        assert_eq!(sends(&s)[0], sends(&s)[1]);
        s.on_turn_started("ws".into(), "cs".into(), 123, 1);
        complete(&mut s, Some("Agent failed after accepting".into()));
        assert!(s.composers["cs"].text.is_empty());
        assert!(s.composers["cs"].queue.is_empty());
    }

    #[test]
    fn rejected_prompt_preserves_new_draft_and_pauses_the_queue() {
        let mut s = setup();
        s.composer("cs").text = "first".into();
        let files = vec![attachment()];
        s.composer("cs").attachments = files.clone();
        assert!(s.start_turn("ws", "cs"));
        s.composer("cs").text = "second".into();
        assert!(s.start_turn("ws", "cs"));
        s.composer("cs").text = "newer".into();
        complete(&mut s, Some("blocked".into()));
        let c = &s.composers["cs"];
        assert_eq!(c.text, "newer");
        assert!(c.attachments.is_empty());
        assert!(c.queue.paused);
        assert_eq!(c.queue.items.len(), 2);
        assert_eq!(c.queue.items[0].text, "first");
        assert_eq!(c.queue.items[0].attachments, files);
        let before = c.queue.items.clone();
        s.send_queued("cs", before[0].id);
        complete(&mut s, Some("still blocked".into()));
        assert_eq!(s.composers["cs"].queue.items, before);
        assert!(s.composers["cs"].queue.paused);
        assert_eq!(sends(&s), ["first", "first"]);
    }

    #[test]
    fn rejected_prompt_from_a_queued_agent_keeps_its_identity() {
        let mut s = setup();
        let cli = crate::backend::CliSend {
            message_id: Some("m".into()),
            mentioned_files: vec!["file".into()],
            ..Default::default()
        };
        s.composer("cs").queue.push_with(
            "queued".into(),
            Default::default(),
            vec![attachment()],
            true,
            cli,
        );
        let before = s.composers["cs"].queue.items.clone();
        s.dispatch_queued("cs");
        complete(&mut s, Some("denied".into()));
        assert_eq!(s.composers["cs"].queue.items, before);
        assert!(s.composers["cs"].queue.paused);
        assert!(s.composers["cs"].text.is_empty());
    }

    fn finish(s: &mut AppState) {
        complete(s, None);
    }

    fn complete(s: &mut AppState, error: Option<String>) {
        s.apply_event(Event::Turn {
            chat_session_id: "cs".into(),
            update: TurnUpdate::Finished {
                turn_id: None,
                cost_usd: None,
                duration_ms: None,
                input_tokens: None,
                output_tokens: None,
                context_tokens: Some(crate::backend::turn::usage::Context::new(42)),
                error,
            },
        });
    }

    #[test]
    fn steering_is_scoped_to_the_live_turn_and_failure_preserves_order() {
        let mut s = setup();
        s.on_turn_started("ws".into(), "cs".into(), 14, 99);
        s.agents.harness.insert("cs".into(), "Claude Code");
        s.composer("cs").text = "first".into();
        s.start_turn("ws", "cs");
        s.composer("cs").text = "urgent".into();
        assert!(s.submit("ws", "cs", true));
        assert!(
            matches!(s.outbox.last(),Some(Command::Steer{id:2,request,..}) if request.turn==Some(99)&&request.prompt=="urgent")
        );
        assert!(s.composer("cs").queue.remove(2).is_none());
        s.finish_steer("cs", 2, Err("failed".into()));
        assert_eq!(
            s.composers["cs"]
                .queue
                .items
                .iter()
                .map(|q| q.text.as_str())
                .collect::<Vec<_>>(),
            ["first", "urgent"]
        );
        s.submit("ws", "cs", true);
        assert!(
            matches!(s.outbox.last(),Some(Command::Steer{id:1,request,..}) if request.prompt=="first")
        );
        s.finish_steer("cs", 1, Ok(()));
        assert_eq!(s.composers["cs"].queue.items.len(), 1);
        assert!(s.live.contains_key("cs"));
        assert!(
            !s.outbox
                .iter()
                .any(|c| matches!(c, Command::StopTurn { .. }))
        );
    }

    #[test]
    fn unsupported_steering_falls_back_to_queue_and_edit_never_consumes_the_draft() {
        let mut s = setup();
        s.on_turn_started("ws".into(), "cs".into(), 14, 99);
        s.agents.harness.insert("cs".into(), "ACP");
        s.composer("cs").text = "later".into();
        assert!(s.submit("ws", "cs", true));
        assert!(!s.outbox.iter().any(|c| matches!(c, Command::Steer { .. })));
        s.composer("cs").text = "independent draft".into();
        assert!(s.composer("cs").queue.edit(1));
        s.composer("cs").queue.editing.as_mut().unwrap().text = "edited".into();
        finish(&mut s);
        assert!(sends(&s).is_empty());
        assert!(s.composer("cs").queue.save_edit());
        s.dispatch_queued("cs");
        assert_eq!(sends(&s), ["edited"]);
        assert_eq!(s.composers["cs"].text, "independent draft");
    }

    #[test]
    fn stopping_a_turn_keeps_queued_prompts_paused_until_the_user_resumes() {
        let mut s = setup();
        for text in ["one", "two", "three"] {
            s.composer("cs").text = text.into();
            assert!(s.start_turn("ws", "cs"));
        }
        s.live.get_mut("cs").unwrap().stopping = true;
        finish(&mut s);
        s.dispatch_queued("cs");
        assert_eq!(sends(&s), ["one"]);
        assert_eq!(s.composers["cs"].queue.items.len(), 2);
        s.composer("cs").text = "fresh".into();
        assert!(s.start_turn("ws", "cs"));
        finish(&mut s);
        assert_eq!(sends(&s), ["one", "fresh", "two"]);
    }

    #[test]
    fn enter_while_running_queues_then_sends_fifo_on_finish() {
        let mut s = setup();
        s.composer("cs").text = "one".into();
        assert!(s.start_turn("ws", "cs"));
        s.composer("cs").text = "two".into();
        assert!(s.start_turn("ws", "cs"));
        s.composer("cs").text = "three".into();
        assert!(s.start_turn("ws", "cs"));
        assert_eq!(sends(&s), ["one"]);
        assert_eq!(s.composers["cs"].queue.items.len(), 2);
        finish(&mut s);
        assert_eq!(sends(&s), ["one", "two"]);
        assert_eq!(s.agents.context_tokens["cs"].tokens, 42);
        finish(&mut s);
        assert_eq!(sends(&s), ["one", "two", "three"]);
        assert!(s.composers["cs"].queue.is_empty());
    }

    #[test]
    fn queued_prompts_wait_for_pending_cards() {
        let mut s = setup();
        s.composer("cs").text = "one".into();
        s.start_turn("ws", "cs");
        s.apply_event(Event::Prompt {
            workspace_id: "ws".into(),
            chat_session_id: "cs".into(),
            prompt: PromptInfo {
                tool_use_id: "t".into(),
                tool_name: "AskUserQuestion".into(),
                input: serde_json::json!({}),
                kind: PromptKind::Question,
                via_mcp: true,
            },
        });
        assert_eq!(
            s.session_state("cs"),
            crate::ui::agent_status::AgentState::NeedsYou
        );
        s.composer("cs").text = "two".into();
        s.start_turn("ws", "cs");
        finish(&mut s);
        // Still waiting on the card.
        assert_eq!(sends(&s), ["one"]);
        s.apply_event(Event::PromptResolved {
            chat_session_id: "cs".into(),
            tool_use_id: "t".into(),
        });
        assert_eq!(sends(&s), ["one", "two"]);
    }

    #[test]
    fn pasted_tokens_expand_and_local_commands_stay_local() {
        let mut s = setup();
        let block = crate::chat_state::PastedBlock::new(1, "long\ntext".into());
        let c = s.composer("cs");
        c.text = format!("see {}", block.marker());
        c.pasted.push(block);
        s.start_turn("ws", "cs");
        assert_eq!(sends(&s), ["see long\ntext"]);

        let mut s = setup();
        s.composer("cs").text = "/add-dir /tmp/x".into();
        assert!(s.start_turn("ws", "cs"));
        assert!(sends(&s).is_empty());
        assert!(s.outbox.iter().any(|c| matches!(
            c,
            Command::SessionDirs { op: crate::backend::DirOp::Add(p), .. } if p == &vec!["/tmp/x".to_string()]
        )));
        s.composer("cs").text = "/plan".into();
        s.start_turn("ws", "cs");
        assert!(s.composers["cs"].options.plan_mode);
        assert!(s.composers["cs"].text.is_empty());
    }
}
