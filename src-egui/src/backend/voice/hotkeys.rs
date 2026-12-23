//! Toggle and physical hold-to-talk shortcuts, sharing the composer's
//! dictation controller. Only an explicit key press can start recording.
use egui::{Context, Event, Key};

#[cfg(test)]
use super::VoiceCmd;
use super::{Command, controller::Phase};
use crate::factory_state::FactoryTab;
use crate::keymap;
use crate::state::{AppState, Pane, View};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Button {
    Key(Key),
    Side(&'static str),
}
#[derive(Debug, Clone, Copy)]
enum Gesture {
    Toggle,
    Press(Button),
    Release(Button),
    Blur,
}

fn visible_chat(s: &AppState) -> Option<&str> {
    let ws = s.selected()?;
    if s.view != View::Workspace
        || ws.worktree_path.is_none()
        || s.agents.forking.contains(&ws.id)
        || !matches!(s.pane(&ws.id), Pane::Chat)
        || s.factory.member(&ws.id).is_some_and(|m| {
            m.role == claudette::model::MembershipRole::Lead
                && s.factory.tab(&m.factory_id) != FactoryTab::Chat
        })
    {
        return None;
    }
    s.active_session_id(&ws.id)
}

fn apply(s: &mut AppState, gesture: Gesture, target: Option<(&str, Option<usize>)>) {
    let c = &s.voice.controller;
    match gesture {
        Gesture::Blur | Gesture::Release(_) => {
            let Some((button, generation)) = s.voice.hold else {
                return;
            };
            if matches!(gesture,Gesture::Release(key) if key!=button) {
                return;
            }
            s.voice.hold = None;
            // The mic or a toggle may already have ended this hold.
            if c.generation() == generation
                && matches!(c.phase(), Phase::Listening { .. })
                && let Some(cs) = c.session().map(str::to_owned)
            {
                super::toggle(s, &cs, None, super::Source::Shortcut);
            }
        }
        Gesture::Toggle if c.session().is_some() => {
            let cs = c.session().unwrap().to_owned();
            s.voice.hold = None;
            if matches!(c.phase(), Phase::Listening { live: true }) {
                super::toggle(s, &cs, None, super::Source::Shortcut);
            } else if let Some(generation) = s.voice.controller.cancel(&cs) {
                s.send(Command::Voice(s.voice.stop(generation)));
            }
        }
        Gesture::Press(_) | Gesture::Toggle => {
            let Some((cs, caret)) = target else { return };
            if !matches!(c.phase(), Phase::Idle | Phase::Error(_)) {
                return;
            }
            super::toggle(s, cs, caret, super::Source::Shortcut);
            if let Gesture::Press(button) = gesture
                && s.voice.controller.session() == Some(cs)
            {
                s.voice.hold = Some((button, s.voice.controller.generation()));
            }
        }
    }
}

/// The controller is updated after releasing egui's input lock. This keeps
/// reading the caret safe and preserves a quick press/release in one frame.
pub(crate) fn handle(ctx: &Context, s: &mut AppState, unblocked: bool) {
    route(ctx, s, unblocked, native_changes());
}

fn route(
    ctx: &Context,
    s: &mut AppState,
    unblocked: bool,
    changes: impl Iterator<Item = (&'static str, bool, bool)>,
) {
    let capture = s.settings_ui.workspace.keyboard.rebinding.as_deref();
    s.voice.captured_modifier = None;
    let (focused, keys, blurred) = ctx.input(|i| {
        (
            i.focused,
            i.events.iter().any(|e| matches!(e, Event::Key { .. })),
            i.events
                .iter()
                .any(|e| matches!(e, Event::WindowFocused(false))),
        )
    });
    let mut changes = changes.peekable();
    if !focused || blurred {
        changes.for_each(drop);
        apply(s, Gesture::Blur, None);
        return;
    }
    if changes.peek().is_none() && !keys {
        return;
    }
    let target = if unblocked && capture.is_none() {
        visible_chat(s).filter(|cs| {
            ctx.memory(|m| m.focused().is_none() || m.has_focus(crate::views::chat::editor_id(cs)))
        })
    } else {
        None
    };
    let may_start = target.is_some();
    let can_toggle = may_start || s.voice.controller.session().is_some();
    let hold = s.os.keymap.effective_of("voice.hold");
    let mut actions = Vec::new();
    let mut captured = None;
    let held = s.voice.hold.map(|h| h.0);
    for (code, down, alone) in changes {
        if !down {
            if held == Some(Button::Side(code)) || !actions.is_empty() {
                actions.push(Gesture::Release(Button::Side(code)));
            }
        } else if alone {
            if capture == Some("voice.hold") {
                captured = Some(code);
            } else if may_start && hold.and_then(|b| b.strip_prefix("code:")) == Some(code) {
                actions.push(Gesture::Press(Button::Side(code)));
            }
        }
    }
    if keys {
        let toggle =
            s.os.keymap
                .effective_of("voice.toggle")
                .and_then(keymap::parse);
        let hold = hold.and_then(keymap::parse);
        let mac = cfg!(target_os = "macos");
        ctx.input_mut(|input| {
            let mut skip_text = false;
            input.events.retain(|event| {
                if std::mem::take(&mut skip_text) && matches!(event, Event::Text(_)) {
                    return false;
                }
                let Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    repeat,
                } = *event
                else {
                    return true;
                };
                let button = Button::Key(physical_key.unwrap_or(key));
                if !pressed {
                    if held == Some(button)
                        || actions
                            .iter()
                            .any(|a| matches!(a,Gesture::Press(b) if *b==button))
                    {
                        actions.push(Gesture::Release(button));
                        return false;
                    }
                    return true;
                }
                let hits = |chord: keymap::Chord| chord.matches(key, physical_key, modifiers, mac);
                let action = if can_toggle && capture.is_none() && toggle.is_some_and(hits) {
                    Gesture::Toggle
                } else if (may_start || held == Some(button))
                    && !(modifiers.ctrl && modifiers.alt)
                    && hold.is_some_and(hits)
                {
                    Gesture::Press(button)
                } else {
                    return true;
                };
                if !repeat {
                    actions.push(action);
                }
                skip_text = true;
                false
            });
        });
    }
    if actions.is_empty() {
        s.voice.captured_modifier = captured;
        return;
    }
    let target = target.map(|cs| (cs.to_owned(), crate::views::chat::dictation_caret(ctx, cs)));
    s.voice.captured_modifier = captured;
    for gesture in actions {
        apply(
            s,
            gesture,
            target.as_ref().map(|(cs, caret)| (cs.as_str(), *caret)),
        );
    }
}

#[cfg(all(target_os = "macos", claudette_speech_bridge, not(test)))]
fn native_changes() -> impl Iterator<Item = (&'static str, bool, bool)> {
    unsafe extern "C" {
        fn claudette_egui_take_modifier() -> u32;
    }
    std::iter::from_fn(|| {
        // SAFETY: the linked Swift function returns one scalar on the UI
        // thread. It only drains local modifier changes in the key window.
        let v = unsafe { claudette_egui_take_modifier() };
        (v != 0).then_some(v)
    })
    .filter_map(decode)
}
#[cfg(not(all(target_os = "macos", claudette_speech_bridge, not(test))))]
fn native_changes() -> impl Iterator<Item = (&'static str, bool, bool)> {
    std::iter::empty()
}

/// Virtual key codes from Events.h and device flags from IOLLEvent.h.
/// A left key still being held must not mask a release on the right.
/// Require an unaccompanied modifier, including excluding Ctrl+Alt (AltGr).
#[cfg(any(test, all(target_os = "macos", claudette_speech_bridge)))]
fn decode(v: u32) -> Option<(&'static str, bool, bool)> {
    let (name, mask, aggregate) = match v >> 24 {
        58 => ("AltLeft", 0x20, 1 << 19),
        61 => ("AltRight", 0x40, 1 << 19),
        56 => ("ShiftLeft", 0x02, 1 << 17),
        60 => ("ShiftRight", 0x04, 1 << 17),
        59 => ("ControlLeft", 0x01, 1 << 18),
        62 => ("ControlRight", 0x2000, 1 << 18),
        55 => ("MetaLeft", 0x08, 1 << 20),
        54 => ("MetaRight", 0x10, 1 << 20),
        _ => return None,
    };
    Some((name, v & mask != 0, v & 0x1e0000 == aggregate))
}

#[cfg(test)]
mod tests;
