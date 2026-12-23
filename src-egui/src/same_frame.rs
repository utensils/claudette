//! Shows what an input did in the frame that carries it.
//!
//! Views draw first and act on a click after, so what a click changes was
//! already painted when it changes. Such a frame shows nothing new and holds
//! the next one back until the display has taken it: one refresh lost. A
//! second layout pass costs a millisecond or two instead, and egui paints
//! only the last pass. Input events reach the first pass alone, so a click
//! acts once.
//!
//! What needs a small read (a chat, a file, the row of a new terminal) gets it
//! within a few milliseconds, so the frame waits that long for it before it
//! goes on: [`Waits`]. A slow disk costs the limit once, and the answer shows
//! when it comes.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use egui::{Context, Event, Id, LayerId};

use crate::backend::{self, Command};
use crate::state::{AppState, View};

/// Passes a frame may take: the input's, what it did, and what followed from
/// that (a closed dialog gives the focus back, a chat is measured).
pub const PASSES: std::num::NonZeroUsize = std::num::NonZeroUsize::new(3).unwrap();

/// The longest a frame waits for reads.
const LIMIT: Duration = Duration::from_millis(5);

/// The same for the first one. An empty window before would only flash.
pub const OPENING: Duration = Duration::from_millis(40);

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Data,
    Chats(String),
    Messages(String),
    Terminal(String),
    File(u64),
}

/// Reads that were asked for and usually take a millisecond or two.
#[derive(Default)]
pub struct Waits(HashSet<Key>);

impl Waits {
    pub fn asked(&mut self, cmd: &Command) {
        let key = match cmd {
            Command::Hydrate => Key::Data,
            Command::LoadSessions { workspace_id } => Key::Chats(workspace_id.clone()),
            Command::LoadMessages {
                chat_session_id,
                before_message_id: None,
            } => Key::Messages(chat_session_id.clone()),
            Command::CreateTerminalTab { workspace_id } => Key::Terminal(workspace_id.clone()),
            Command::ReadFile { request, .. } => Key::File(*request),
            _ => return,
        };
        // Those of a paired machine take a trip over the network.
        let away = match &key {
            Key::Chats(id) | Key::Messages(id) | Key::Terminal(id) => {
                backend::remote::ids::is_remote(id)
            }
            Key::Data | Key::File(_) => false,
        };
        if !away {
            self.0.insert(key);
        }
    }

    pub fn answered(&mut self, event: &backend::Event) {
        use backend::Event as E;
        let key = match event {
            E::Hydrated(_) | E::HydrateFailed(_) => Key::Data,
            E::Sessions { workspace_id, .. } => Key::Chats(workspace_id.clone()),
            E::SessionListFailed(workspace_id) => Key::Chats(workspace_id.clone()),
            E::Messages {
                chat_session_id, ..
            } => Key::Messages(chat_session_id.clone()),
            E::TerminalTabCreated { workspace_id, .. } => Key::Terminal(workspace_id.clone()),
            E::MessagesFailed {
                chat_session_id, ..
            } => Key::Messages(chat_session_id.clone()),
            E::FileContent { request, .. } => Key::File(*request),
            _ => return,
        };
        self.0.remove(&key);
    }

    pub fn done(&self) -> bool {
        self.0.is_empty()
    }
}

/// When the current frame stops waiting. Its passes share one allowance.
#[derive(Default)]
pub struct Deadline(Option<(u64, Instant)>);

impl Deadline {
    /// Until when `frame` waits: `limit` from the first time it does.
    pub fn of(&mut self, frame: u64, limit: Duration) -> Instant {
        match self.0 {
            Some((of, until)) if of == frame => until,
            _ if limit.is_zero() => Instant::now(),
            _ => {
                let until = Instant::now() + limit;
                self.0 = Some((frame, until));
                until
            }
        }
    }
}

/// Call `step` with the time left until it returns false or the time is up,
/// however much there is to do.
pub fn until(deadline: Instant, mut step: impl FnMut(Duration) -> bool) {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || !step(left) {
            return;
        }
    }
}

/// What the pass drew from. A key that changes it needs another pass.
#[derive(PartialEq)]
struct Shown {
    view: View,
    workspace: Option<String>,
    palette: bool,
    finder: bool,
    modal: Option<LayerId>,
    focus: Option<Id>,
}

impl Shown {
    fn now(ctx: &Context, s: &AppState) -> Self {
        let (modal, focus) = ctx.memory(|m| (m.top_modal_layer(), m.focused()));
        Self {
            view: s.view,
            workspace: s.selected_workspace.clone(),
            palette: s.palette.is_some(),
            finder: s.finder.is_some(),
            modal,
            focus,
        }
    }
}

/// One layout pass.
pub struct Pass {
    shown: Shown,
    clicked: bool,
    pressed: bool,
    /// An earlier pass of this frame had the click or key.
    follows: bool,
}

impl Pass {
    /// Call before the pass handles any input.
    pub fn begin(ctx: &Context, s: &AppState) -> Self {
        let (clicked, pressed) = ctx.input(|i| {
            let key = |e: &Event| matches!(e, Event::Key { pressed: true, .. });
            (i.pointer.any_click(), i.events.iter().any(key))
        });
        let frame = ctx.cumulative_frame_nr();
        let id = Id::unique("same-frame");
        if clicked || pressed {
            ctx.data_mut(|d| d.insert_temp(id, frame));
        }
        let had = ctx.data(|d| d.get_temp(id)) == Some(frame);
        Self {
            shown: Shown::now(ctx, s),
            clicked,
            pressed,
            follows: had && ctx.current_pass_index() > 0,
        }
    }

    /// How long to wait for reads: only a click or a key is worth it. A drag or
    /// an animation changes something every frame, and there the next frame
    /// is as good.
    pub fn patience(&self) -> Duration {
        if self.waits() { LIMIT } else { Duration::ZERO }
    }

    fn waits(&self) -> bool {
        self.clicked || self.pressed || self.follows
    }

    /// Call once the pass's actions are applied. `acted`: there were any.
    /// `read`: an answer came after layout.
    pub fn end(self, ctx: &Context, s: &AppState, acted: bool, read: bool) {
        let changed = || Shown::now(ctx, s) != self.shown;
        // egui counts a dialog as open for a pass after it closed, and until
        // then nothing takes the focus back.
        let closed = self.follows && self.shown.modal.is_some();
        if self.clicked || (self.waits() && (acted || read || closed || changed())) {
            ctx.request_discard("show what the input did");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modal, Modifiers, PointerButton, RawInput, Rect, pos2, vec2};

    #[test]
    fn a_frame_waits_once_however_much_comes_in() {
        let limit = Duration::from_millis(20);
        let mut deadline = Deadline::default();
        let first = deadline.of(1, limit);
        assert_eq!(deadline.of(1, limit), first, "its passes share the time");
        // Answers that never stop, none of them the one waited for.
        let mut taken = 0;
        until(first, |_| {
            std::thread::sleep(Duration::from_millis(1));
            taken += 1;
            true
        });
        assert!((1..=20).contains(&taken), "{taken}");
        until(first, |_| panic!("the time is up"));
        until(deadline.of(1, limit), |_| panic!("also in the next pass"));
        assert!(deadline.of(2, limit) > first);
        until(deadline.of(3, Duration::ZERO), |_| panic!("no time at all"));
    }

    /// Draws a button that opens a dialog, which a key closes. Returns what
    /// each pass drew: (dialog, whether egui still counts one as open).
    fn frame(ctx: &Context, s: &mut AppState, events: Vec<Event>) -> Vec<(bool, bool)> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(200., 200.))),
            events,
            ..Default::default()
        };
        let mut passes = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            let pass = Pass::begin(&ctx, s);
            let clicked = ui.button("open").clicked();
            let open = s.palette.is_some();
            passes.push((open, ctx.memory(|m| m.top_modal_layer().is_some())));
            let mut acted = false;
            if open {
                Modal::new(Id::unique("dialog")).show(&ctx, |ui| ui.label("dialog"));
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    s.palette = None;
                    acted = true;
                }
            }
            if clicked {
                s.palette = Some(Default::default());
                acted = true;
            }
            pass.end(&ctx, s, acted, false);
        });
        out.textures_delta.clear(); // no renderer here
        passes
    }

    fn context() -> Context {
        let ctx = Context::default();
        ctx.options_mut(|o| o.max_passes = PASSES);
        ctx
    }

    fn button(pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos2(20., 10.)),
            Event::PointerButton {
                pos: pos2(20., 10.),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn key(key: egui::Key) -> Vec<Event> {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    }

    #[test]
    fn a_click_and_a_key_show_in_their_own_frame() {
        let (ctx, mut s) = (context(), AppState::default());
        frame(&ctx, &mut s, Vec::new());
        frame(&ctx, &mut s, button(true));
        let drew = frame(&ctx, &mut s, button(false));
        assert!(!drew[0].0 && drew.last().unwrap().0, "{drew:?}");
        frame(&ctx, &mut s, Vec::new());
        let drew = frame(&ctx, &mut s, key(egui::Key::Escape));
        assert_eq!(
            drew.last(),
            Some(&(false, false)),
            "gone, and egui knows: {drew:?}"
        );
    }

    #[test]
    fn a_key_that_does_nothing_takes_one_pass() {
        let (ctx, mut s) = (context(), AppState::default());
        frame(&ctx, &mut s, Vec::new());
        assert_eq!(frame(&ctx, &mut s, key(egui::Key::A)).len(), 1);
        assert_eq!(frame(&ctx, &mut s, Vec::new()).len(), 1);
    }

    #[test]
    fn a_frame_waits_for_small_local_reads_only() {
        let mut w = Waits::default();
        w.asked(&Command::RefreshMetrics { range: None });
        w.asked(&Command::LoadMessages {
            chat_session_id: "c".into(),
            before_message_id: Some("m".into()),
        });
        assert!(w.done());
        w.asked(&Command::LoadSessions {
            workspace_id: "w".into(),
        });
        assert!(!w.done());
        w.answered(&backend::Event::SessionListFailed("other".into()));
        assert!(!w.done());
        w.answered(&backend::Event::SessionListFailed("w".into()));
        assert!(w.done());
    }
}
