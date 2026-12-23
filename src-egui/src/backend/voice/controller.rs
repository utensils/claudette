//! The dictation state machine, free of IO: which phase the mic is in, which
//! chat it writes to, and how a streaming transcript is spliced into that
//! chat's draft.
//!
//! `Idle → Listening → Transcribing → Idle`, or `→ Error(msg)` from either
//! live phase. A new click from `Idle` or `Error` starts over. Every session
//! gets a fresh generation, and engine reports for any other generation are
//! dropped, so a late callback from an old session never edits the draft.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    /// Capturing. `live` turns true once the engine confirms the microphone
    /// is open (or a transcript arrives); before that the click is waiting
    /// on `prepare()` and any permission prompt.
    Listening {
        live: bool,
    },
    /// Stopped by the user; waiting for the final transcript.
    Transcribing,
    Error(String),
}

/// What the click asks the worker to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Directive {
    Start {
        generation: u64,
    },
    Stop {
        generation: u64,
    },
    /// Finalizing; the click is ignored.
    Wait,
}

/// The mic button's look for one chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indicator {
    Idle,
    Starting,
    Listening,
    Finishing,
}

#[derive(Debug, Default)]
pub struct Controller {
    phase: Phase,
    generation: u64,
    session: Option<String>,
    /// Byte offset in the draft where dictated text starts.
    anchor: usize,
    /// What dictation currently owns at `anchor` (separators included).
    inserted: String,
    /// Follow the editor selection until the first non-empty transcript.
    selection: Option<std::ops::Range<usize>>,
    /// A text update arrives between egui frames, sometimes in another tab.
    caret_after: Option<(String, usize)>,
    /// Pad with a space before / after the transcript.
    lead: bool,
    trail: bool,
}

impl Controller {
    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// The chat session dictation writes to.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn indicator(&self, chat_session_id: &str) -> Indicator {
        if self.session.as_deref() != Some(chat_session_id) {
            return Indicator::Idle;
        }
        match self.phase {
            Phase::Listening { live: false } => Indicator::Starting,
            Phase::Listening { live: true } => Indicator::Listening,
            Phase::Transcribing => Indicator::Finishing,
            Phase::Idle | Phase::Error(_) => Indicator::Idle,
        }
    }

    /// The last failure, for the mic's hover text.
    pub fn error(&self) -> Option<&str> {
        match &self.phase {
            Phase::Error(m) => Some(m),
            _ => None,
        }
    }

    /// A mic click in `chat_session_id`, whose draft is `draft` with the
    /// caret at char index `caret` (end of the draft when unknown).
    pub fn toggle(
        &mut self,
        chat_session_id: &str,
        draft: &str,
        caret: Option<usize>,
    ) -> Directive {
        match self.phase {
            Phase::Idle | Phase::Error(_) => {
                self.generation += 1;
                self.session = Some(chat_session_id.to_string());
                self.selection = None;
                self.caret_after = None;
                self.anchor_at(draft, caret);
                self.phase = Phase::Listening { live: false };
                Directive::Start {
                    generation: self.generation,
                }
            }
            Phase::Listening { .. } => {
                self.phase = Phase::Transcribing;
                Directive::Stop {
                    generation: self.generation,
                }
            }
            Phase::Transcribing => Directive::Wait,
        }
    }

    /// Abandon only this draft's capture. Ignore all late engine text.
    pub fn cancel(&mut self, cs: &str) -> Option<u64> {
        if self.session() != Some(cs) {
            return None;
        }
        let stop = matches!(self.phase, Phase::Listening { .. }).then_some(self.generation);
        self.reset(Phase::Idle);
        stop
    }

    fn current(&self, generation: u64) -> bool {
        generation == self.generation
            && matches!(self.phase, Phase::Listening { .. } | Phase::Transcribing)
    }

    /// The microphone is open for `generation`.
    pub(super) fn recording(&self, generation: u64) -> bool {
        generation == self.generation && matches!(self.phase, Phase::Listening { live: true })
    }

    pub fn follow_selection(&mut self, cs: &str, selection: std::ops::Range<usize>) {
        if self.session() == Some(cs) && self.inserted.is_empty() {
            self.selection = Some(selection);
        }
    }

    pub fn take_caret(&mut self, cs: &str) -> Option<usize> {
        if self.caret_after.as_ref()?.0 != cs {
            return None;
        }
        self.caret_after.take().map(|(_, pos)| pos)
    }

    /// The engine opened the microphone.
    pub fn started(&mut self, generation: u64) {
        if generation == self.generation && matches!(self.phase, Phase::Listening { .. }) {
            self.phase = Phase::Listening { live: true };
        }
    }

    /// A streaming transcript: replace what dictation wrote so far.
    pub fn partial(&mut self, generation: u64, text: &str, draft: &mut String) {
        if !self.current(generation) {
            return;
        }
        if matches!(self.phase, Phase::Listening { .. }) {
            self.phase = Phase::Listening { live: true };
        }
        self.splice(draft, text);
    }

    /// The final transcript: commit it and return to `Idle`. An empty final
    /// keeps whatever the partials wrote.
    pub fn finish(&mut self, generation: u64, text: &str, draft: &mut String) {
        if !self.current(generation) {
            return;
        }
        if !text.is_empty() || self.inserted.is_empty() {
            self.splice(draft, text);
        }
        self.reset(Phase::Idle);
    }

    /// The engine failed. Returns the message to show when it applied.
    /// Text already dictated stays in the draft.
    pub fn fail(&mut self, generation: u64, message: &str) -> Option<String> {
        if !self.current(generation) {
            return None;
        }
        self.reset(Phase::Error(message.to_string()));
        Some(message.to_string())
    }

    /// No final transcript arrived after a stop: give up waiting.
    pub fn timeout(&mut self, generation: u64) {
        if generation == self.generation && self.phase == Phase::Transcribing {
            self.reset(Phase::Idle);
        }
    }

    fn reset(&mut self, phase: Phase) {
        self.phase = phase;
        self.session = None;
        self.selection = None;
        self.inserted.clear();
    }

    fn anchor_at(&mut self, draft: &str, caret: Option<usize>) {
        self.anchor = caret
            .and_then(|ci| draft.char_indices().nth(ci).map(|(b, _)| b))
            .unwrap_or(draft.len());
        self.lead = draft[..self.anchor]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace());
        self.trail = draft[self.anchor..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace());
        self.inserted.clear();
    }

    fn splice(&mut self, draft: &mut String, transcript: &str) {
        let transcript = transcript.trim();
        if self.inserted.is_empty() {
            if transcript.is_empty() {
                return;
            }
            if let Some(range) = self.selection.take() {
                // React's insertTranscriptAtSelection uses the current selection.
                // egui offsets count Unicode scalar values, Rust slices count bytes.
                self.anchor_at(draft, Some(range.start));
                let end = draft
                    .char_indices()
                    .nth(range.end)
                    .map_or(draft.len(), |(i, _)| i);
                if end > self.anchor {
                    self.inserted = draft[self.anchor..end].to_owned();
                    self.trail = draft[end..]
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_whitespace());
                }
            }
        }
        let end = self.anchor + self.inserted.len();
        if draft.get(self.anchor..end) != Some(self.inserted.as_str()) {
            // The user edited around the dictated text: leave their edit
            // alone and keep dictating at the end of the draft.
            self.anchor_at(draft, None);
        }
        let text = if transcript.is_empty() {
            String::new()
        } else {
            let lead = if self.lead { " " } else { "" };
            let trail = if self.trail { " " } else { "" };
            format!("{lead}{transcript}{trail}")
        };
        let end = self.anchor + self.inserted.len();
        draft.replace_range(self.anchor..end, &text);
        let after = draft[..self.anchor + text.len()].chars().count();
        self.caret_after = self.session.clone().map(|cs| (cs, after));
        self.inserted = text;
    }
}
