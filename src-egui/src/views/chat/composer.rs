//! Chat composer:
//! a `--chat-input-bg` card inset 6px from the pane edges, holding the
//! pinned-prompt chips, the editor (Enter sends,
//! Shift+Enter inserts a newline) and the toolbar: `+`, model picker, Plan,
//! Thinking, usage, the context meter, mic and the send button.

use crate::ui::chrome::ControlHint;
use egui::{
    Color32, Frame, Id, Key, Margin, Modifiers, Rect, Response, Sense, Stroke, StrokeKind,
    TextEdit, Ui, Vec2, pos2, vec2,
};

use super::hotkey;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::chrome::text_wash;
use crate::ui::icons;
use crate::ui::primitives::{Button, ButtonVariant, radius, text_font};
use crate::views::Cx;

mod account;
mod attach;
pub(crate) mod chips;
pub(crate) mod decor;
mod flags;
mod mention;
mod meter;
mod overflow;
mod paste;
mod reasoning;
mod remote;
mod stop;
mod usage;
mod voice_meter;

/// The agent left or entered plan mode, or its plan was approved.
pub(crate) fn set_plan_mode(s: &mut AppState, cs: &str, on: bool) {
    let c = s.composer(cs);
    c.dirty_options = true;
    c.options.plan_mode = on;
    s.set_setting(&format!("plan_mode:{cs}"), on.to_string());
}

pub(crate) fn toggle_thinking(s: &mut AppState, cs: &str) {
    let next = {
        let c = s.composer(cs);
        c.dirty_options = true;
        c.options.thinking = !c.options.thinking;
        c.options.thinking
    };
    s.set_setting(&format!("thinking_enabled:{cs}"), next.to_string());
}

pub(crate) fn set_model(s: &mut AppState, cs: &str, m: &super::model_picker::PickerModel) {
    let previous = {
        let o = &s.composer(cs).options;
        (o.model.clone(), o.backend_id.clone())
    };
    let (model_id, backend_id, fast, thinking, effort) = {
        let c = s.composer(cs);
        c.dirty_options = true;
        let o = &mut c.options;
        o.model = Some(m.id.clone());
        o.backend_id = m.backend_id.clone();
        o.apply_context_limit(*crate::claude_models::DISABLE_1M);
        if !m.caps.fast {
            o.fast = false;
        }
        if !m.caps.thinking {
            o.thinking = false;
        }
        if !m.caps.effort
            || o.effort
                .as_deref()
                .is_some_and(|e| !super::model_picker::efforts(Some(m)).contains(&e))
        {
            o.effort = None;
        }
        (
            o.model.clone().unwrap_or_default(),
            m.backend_id.clone(),
            o.fast,
            o.thinking,
            o.effort.clone(),
        )
    };
    crate::chat_state::remote_control::model_changed(s, cs);
    // A card raised by the previous model cannot be answered by the next one.
    if previous.0.is_some() && previous != (Some(model_id.clone()), backend_id.clone()) {
        s.agents.prompts.remove(cs);
    }
    crate::remote_state::model_changed(s, cs, previous);
    s.set_setting(&format!("model:{cs}"), model_id);
    s.set_setting(
        &format!("model_provider:{cs}"),
        backend_id.unwrap_or_else(|| "anthropic".to_string()),
    );
    if !fast {
        s.set_setting(&format!("fast_mode:{cs}"), "false");
    }
    if !thinking {
        s.set_setting(&format!("thinking_enabled:{cs}"), "false");
    }
    if effort.is_none() {
        s.set_setting(&format!("effort_level:{cs}"), "auto");
    }
}

pub(crate) fn toggle_plan(s: &mut AppState, cs: &str) {
    let next = {
        let c = s.composer(cs);
        c.dirty_options = true;
        c.options.plan_mode = !c.options.plan_mode;
        c.options.plan_mode
    };
    s.set_setting(&format!("plan_mode:{cs}"), next.to_string());
}

pub(crate) fn toggle_fast(s: &mut AppState, cs: &str) {
    let next = {
        let c = s.composer(cs);
        c.dirty_options = true;
        c.options.fast = !c.options.fast;
        c.options.fast
    };
    s.set_setting(&format!("fast_mode:{cs}"), next.to_string());
}

pub(crate) fn set_effort(s: &mut AppState, cs: &str, e: Option<String>) {
    let val = e.clone().unwrap_or_else(|| "auto".to_string());
    let c = s.composer(cs);
    c.dirty_options = true;
    c.options.effort = e;
    s.set_setting(&format!("effort_level:{cs}"), val);
}

/// Character offset shared by the mic button and keyboard dictation.
pub(crate) fn dictation_caret(ctx: &egui::Context, cs: &str) -> Option<usize> {
    egui::TextEdit::load_state(ctx, editor_id(cs))
        .and_then(|st| st.cursor.char_range())
        .map(|r| r.primary.index.0)
}

#[derive(Clone)]
struct SavedSelection {
    draft: u64,
    range: std::ops::Range<usize>,
}

// Don't put the draft in egui's debug ID registry.
fn draft_hash(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}

fn dictation_range(
    ctx: &egui::Context,
    id: Id,
    draft: &str,
    editing: bool,
) -> Option<std::ops::Range<usize>> {
    let cursor = TextEdit::load_state(ctx, id)?.cursor.char_range()?;
    let (a, b) = (cursor.primary.index.0, cursor.secondary.index.0);
    let range = a.min(b)..a.max(b);
    ctx.data_mut(|data| {
        if editing {
            if range.is_empty() {
                data.remove::<SavedSelection>(id);
            } else {
                data.insert_temp(
                    id,
                    SavedSelection {
                        draft: draft_hash(draft),
                        range: range.clone(),
                    },
                );
            }
        } else if let Some(saved) = data.get_temp::<SavedSelection>(id) {
            if saved.draft == draft_hash(draft) {
                return Some(saved.range);
            }
            data.remove::<SavedSelection>(id);
        }
        Some(range)
    })
}

/// The editor's widget id (the slash popup moves its caret).
pub fn editor_id(cs: &str) -> Id {
    Id::unique(("composer", cs))
}

/// Margin around the input card.
const MARGIN: f32 = 6.0;
/// `--fs-md` × `--lh-body` (14px × 1.55).
const FONT: f32 = 14.0;
const LINE_H: f32 = 21.7;
/// Editor padding.
const PAD_TOP: f32 = 14.0;
const PAD_BOTTOM: f32 = 8.0;
const PAD_X: f32 = 18.0;
/// The editor's height with an empty draft (the placeholder plus padding).
const MIN_EDITOR_H: f32 = 71.0;
/// The text box is inline, so its line leaves this below it.
const WRAP_GAP: f32 = 5.3;
/// `max-height: max(160px, var(--composer-h))`.
const MAX_EDITOR_H: f32 = 160.0;
/// The chips bar around 26px pills.
const PINNED_H: f32 = 6.0 + 26.0 + 2.0;
/// The toolbar row around 32px controls.
const CONTROLS_H: f32 = 8.0 + 32.0 + 8.0;

/// Grow with the draft between the chosen height and the maximum.
fn editor_h(lines: usize, chosen: f32) -> f32 {
    (PAD_TOP + PAD_BOTTOM + lines as f32 * LINE_H)
        .clamp(MIN_EDITOR_H.max(chosen), MAX_EDITOR_H.max(chosen))
}

/// Rows the wrapped draft takes.
fn lines(ui: &Ui, s: &AppState, cs: &str) -> usize {
    s.composers.get(cs).map_or(1, |c| {
        let width = ui.available_width() - MARGIN * 2. - 2. - left_pad(c.input.shell) - PAD_X;
        let font = editor_font(c.input.shell);
        let g = ui.fonts_mut(|f| f.layout(c.text.clone(), font, Color32::WHITE, width));
        g.rows.len().max(1)
    })
}

fn editor_font(shell: bool) -> egui::FontId {
    if shell {
        mono(FONT, Weight::Regular)
    } else {
        sans(FONT, Weight::Regular)
    }
}

fn left_pad(shell: bool) -> f32 {
    if shell { decor::SHELL_LEFT } else { PAD_X }
}

fn has_pins(s: &AppState, workspace_id: &str) -> bool {
    s.workspace(workspace_id)
        .and_then(|w| s.pinned_prompts.get(&w.repository_id))
        .is_some_and(|p| !p.is_empty())
}

fn chips_h(ui: &Ui, s: &AppState, t: &ThemeTokens, cs: &str) -> f32 {
    let card_w = ui.available_width() - MARGIN * 2.0 - 2.0;
    chips::height(ui, t, s, cs, card_w)
}

/// Measure once per frame. The queue and attachment rows scroll within
/// their own slots so a long draft never pushes Send or Stop off screen.
pub(super) struct Layout {
    queue: f32,
    chips: f32,
    pins: f32,
    editor: f32,
}
impl Layout {
    pub(super) fn height(&self) -> f32 {
        self.queue + self.pins + self.chips + self.editor + WRAP_GAP + CONTROLS_H + MARGIN + 2.
    }
}

pub(super) fn measure(
    ui: &Ui,
    s: &AppState,
    t: &ThemeTokens,
    workspace_id: &str,
    cs: &str,
) -> Layout {
    let h = ui.available_height();
    let pins = if has_pins(s, workspace_id) {
        PINNED_H
    } else {
        0.
    };
    let compact = h < 490.;
    let queue = super::queue::height(s, cs, compact);
    let files = super::transcript::gallery::drafts::height(s, cs);
    let chips = if files > 0. {
        let others = (chips_h(ui, s, t, cs) - files).min((h * 0.2).max(60.));
        (if compact { 54. } else { files }) + others
    } else {
        chips_h(ui, s, t, cs).min(if compact { 32. } else { h * 0.3 })
    } + chips::note_height(s, workspace_id, cs);
    let max_editor = (h - 105. - queue - chips - pins - WRAP_GAP - CONTROLS_H - MARGIN - 2.)
        .max(PAD_TOP + LINE_H + PAD_BOTTOM);
    Layout {
        queue,
        chips,
        pins,
        editor: editor_h(lines(ui, s, cs), decor::chosen_height(s, h)).min(max_editor),
    }
}

const REFOCUS: &str = "composer-refocus";

#[derive(Clone, Default)]
struct RefocusRequest {
    pass: u64,
    workspace_id: String,
}

/// The terminal's focus-chat and toggle-panel keys hand the keyboard to the composer.
pub(crate) fn refocus_after(ctx: &egui::Context, s: &AppState, cmd: &crate::keymap::ShellCmd) {
    use crate::keymap::ShellCmd as C;
    if matches!(
        cmd,
        C::TerminalFocusChat | C::ToggleTerminal | C::CycleTab(_)
    ) && let Some(ws) = s
        .selected_workspace
        .as_deref()
        .filter(|ws| matches!(s.pane(ws), crate::state::Pane::Terminal))
    {
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| {
            d.insert_temp(
                Id::unique(REFOCUS),
                RefocusRequest {
                    pass,
                    workspace_id: ws.to_owned(),
                },
            );
        });
    }
}

/// Put the caret after restored text, even when a prompt owns the focus.
pub(crate) fn focus_end(ctx: &egui::Context, cs: &str, text: &str) {
    let id = editor_id(cs);
    ctx.memory_mut(|m| m.request_focus(id));
    place_caret(ctx, id, text.chars().count());
    ctx.request_repaint();
}

fn place_caret(ctx: &egui::Context, id: Id, index: usize) {
    if let Some(mut state) = TextEdit::load_state(ctx, id) {
        let end = egui::text::CCursor::new(index);
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ctx, id);
    }
}

/// Escape, or Backspace in an empty command, goes back to writing a message.
fn shell_keys(ui: &mut Ui, s: &mut AppState, cs: &str, editor_id: Id) -> bool {
    let c = s.composer(cs);
    let empty = c.text.is_empty();
    let leave = c.input.shell
        && ui.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Escape)
                || (empty && i.consume_key(Modifiers::NONE, Key::Backspace))
        });
    if leave {
        c.input.shell = false;
        ui.memory_mut(|m| m.request_focus(editor_id));
    }
    leave
}

/// Shift+↑/↓ walk earlier prompts; Backspace and Delete take a whole paste
/// token.
fn edit_keys(ui: &mut Ui, s: &mut AppState, cs: &str, editor_id: Id) {
    let (back, on) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::SHIFT, Key::ArrowUp),
            i.consume_key(Modifiers::SHIFT, Key::ArrowDown),
        )
    });
    if back || on {
        if crate::chat_state::input::recall(s, cs, back) {
            let text = s.composer(cs).text.clone();
            focus_end(ui.ctx(), cs, &text);
        }
        return;
    }
    let range = TextEdit::load_state(ui.ctx(), editor_id).and_then(|st| st.cursor.char_range());
    let Some(caret) = range.filter(|r| r.is_empty()).map(|r| r.primary.index.0) else {
        return;
    };
    let c = s.composer(cs);
    for (key, forward) in [(Key::Backspace, false), (Key::Delete, true)] {
        if ui.input(|i| i.modifiers.is_none() && i.key_pressed(key))
            && let Some(at) =
                crate::chat_state::input::delete_token(&mut c.text, &c.pasted, caret, forward)
        {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            place_caret(ui.ctx(), editor_id, at);
        }
    }
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    workspace_id: &str,
    cs: &str,
    layout: Layout,
) {
    let t = cx.t;
    let running = s.session_running(cs);
    let editor_id = editor_id(cs);
    let total_h = layout.height();
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), total_h), Sense::hover());
    let queue_h = layout.queue;
    if queue_h > 0.0 {
        super::queue::show(
            ui,
            s,
            t,
            Rect::from_min_size(slot.min, vec2(slot.width(), queue_h)),
            cs,
        );
    }
    let card = Rect::from_min_max(
        pos2(slot.left() + MARGIN, slot.top() + queue_h),
        pos2(slot.right() - MARGIN, slot.bottom() - MARGIN),
    );
    // Files dropped on the window attach to the open composer.
    let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if !dropped.is_empty() {
        s.send(crate::backend::Command::AttachPaths {
            chat_session_id: cs.to_string(),
            paths: dropped,
        });
    }
    let p = ui.painter().clone();
    p.add(t.shadow_md.to_egui().as_shape(card, radius(t.radii.xl)));
    p.rect(
        card,
        radius(t.radii.xl),
        t.c.chat_input_bg,
        Stroke::new(
            1.0,
            if ui.memory(|m| m.has_focus(editor_id)) {
                t.c.text_dim
            } else {
                t.c.sidebar_border
            },
        ),
        StrokeKind::Inside,
    );
    if s.composer(cs).input.shell {
        decor::card(ui, t, card, ui.memory(|m| m.has_focus(editor_id)));
    }
    let mut y = card.top() + 1.0;

    // Context chips: directories, attachments, collapsed pastes.
    let ch = layout.chips;
    if ch > 0.0 {
        let row = Rect::from_min_size(pos2(card.left() + 1.0, y), vec2(card.width() - 2.0, ch));
        chips::show(ui, s, t, row, workspace_id, cs);
        y += ch;
    }

    // Pinned prompts row.
    if has_pins(s, workspace_id) {
        let row = Rect::from_min_size(
            pos2(card.left() + 1.0, y),
            vec2(card.width() - 2.0, PINNED_H),
        );
        super::pins::show(ui, s, t, row, workspace_id, cs);
        y += PINNED_H;
    }

    // Editor.
    if let Some(index) = s.voice.controller.take_caret(cs) {
        ui.data_mut(|data| data.remove::<SavedSelection>(editor_id));
        place_caret(ui.ctx(), editor_id, index);
    }
    // A dialog takes the keyboard: without this, a dialog with no field of
    // its own leaves typing, Tab and Enter going to the draft behind it.
    // Focus comes back below once it closes.
    // Read before `data_mut`: egui's context lock is not re-entrant.
    let now = ui.ctx().cumulative_pass_nr();
    let should_refocus = ui.data_mut(|d| {
        let req = d.get_temp::<RefocusRequest>(Id::unique(REFOCUS))?;
        if now.saturating_sub(req.pass) > 1 {
            d.remove_temp::<RefocusRequest>(Id::unique(REFOCUS));
            return None;
        }
        if req.workspace_id == workspace_id {
            d.remove_temp::<RefocusRequest>(Id::unique(REFOCUS));
            Some(())
        } else {
            None
        }
    });
    ui.memory_mut(|m| {
        if m.top_modal_layer().is_some() {
            m.surrender_focus(editor_id);
        } else if should_refocus.is_some() {
            m.request_focus(editor_id);
        }
    });
    // Native Escape clears egui focus before the editor gets the key.
    let focused = ui.memory(|m| {
        m.top_modal_layer().is_none()
            && (m.has_focus(editor_id)
                || (m.had_focus_last_frame(editor_id) && m.focused().is_none()))
    });
    if focused {
        paste::intercept(ui, s, cs, editor_id);
    }
    let took_keys = focused && shell_keys(ui, s, cs, editor_id);
    let slash_took_keys = took_keys
        || (focused && mention::popup(ui, s, t, card, workspace_id, cs))
        || super::composer_extras::slash_popup(ui, s, t, card, workspace_id, cs, focused);
    if focused && !slash_took_keys {
        edit_keys(ui, s, cs, editor_id);
    }
    // Tab leaves the draft, as it leaves a textarea; the popups above take it
    // first. The editor keeps egui's Tab lock so Shift+Tab stays plan mode.
    let leaving = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
    if leaving {
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::Next));
    }
    let shell = s.composer(cs).input.shell;
    // Enter sends, or queues while a turn runs.
    let steer_pressed = focused
        && !slash_took_keys
        && s.os
            .keymap
            .effective_of("chat.steer-immediate")
            .and_then(crate::keymap::parse)
            .is_some_and(|chord| {
                ui.input_mut(|i| {
                    let mut matched = false;
                    i.events.retain(|e| {
                        if let egui::Event::Key {
                            key,
                            physical_key,
                            modifiers,
                            pressed: true,
                            repeat,
                            ..
                        } = e
                            && chord.matches(
                                *key,
                                *physical_key,
                                *modifiers,
                                cfg!(target_os = "macos"),
                            )
                        {
                            matched |= !*repeat;
                            return false;
                        }
                        true
                    });
                    matched
                })
            });
    if running
        && focused
        && !slash_took_keys
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.top_modal_layer().is_none())
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
    {
        stop::press(ui.ctx(), s, cs);
    }
    if !running {
        stop::clear(ui.ctx(), cs);
    }
    let send_pressed =
        focused && !slash_took_keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let eh = layout.editor;
    let input = Rect::from_min_max(pos2(card.left() + 1.0, y), pos2(card.right() - 1.0, y + eh));
    if shell {
        decor::shell_tag(ui, t, input, card);
    } else if s.composer(cs).options.plan_mode {
        decor::plan(ui, t, input, card);
    }
    let editor = Rect::from_min_max(
        pos2(card.left() + 1.0 + left_pad(shell), y + PAD_TOP),
        pos2(card.right() - 1.0 - PAD_X, y + eh - PAD_BOTTOM),
    );
    // Keep the last deliberate highlight. Clicking the microphone removes
    // TextEdit focus and collapses its range before the response is clicked.
    let editing = focused
        && ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Cut
                )
            })
        })
        || ui.input(|i| {
            i.pointer.primary_down() && i.pointer.interact_pos().is_some_and(|p| editor.contains(p))
        });
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(editor));
    child.spacing_mut().item_spacing = vec2(0.0, 0.0);
    // Placeholder.
    child.visuals_mut().weak_text_color = Some(t.c.text_faint);
    let preparing = s.environment.preparing(workspace_id) && !running;
    let env_hint = s.environment.hint(workspace_id).filter(|_| preparing);
    let has_refs = s.documents.refs.get(cs).is_some_and(|r| !r.is_empty());
    let composer = s.composer(cs);
    let placeholder = env_hint.unwrap_or_else(|| {
        let key = if shell {
            "composer_placeholder_shell"
        } else if running {
            "composer_placeholder_queued"
        } else if has_refs {
            "composer_placeholder_with_refs"
        } else {
            "composer_placeholder_idle"
        };
        crate::i18n::t("chat", key).to_owned()
    });
    let pasted = &composer.pasted;
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
        decor::layout(
            ui,
            t,
            text.as_str(),
            pasted,
            shell,
            editor_font(shell),
            width,
        )
    };
    egui::ScrollArea::vertical()
        .id_salt(("composer-scroll", cs))
        .max_height(editor.height())
        .min_scrolled_height(1.)
        .auto_shrink([false, true])
        // The caret stays in view without a glide, which egui would run (and
        // repaint for) after every key.
        .animated(false)
        .show(&mut child, |ui| {
            ui.add(
                TextEdit::multiline(&mut composer.text)
                    .id(editor_id)
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .desired_width(editor.width())
                    .desired_rows(1)
                    .font(editor_font(shell))
                    .text_color(t.c.text_primary)
                    .lock_focus(true)
                    .layouter(&mut layouter)
                    .hint_text(
                        text_font(placeholder, editor_font(shell), t.c.text_faint)
                            .line_height(Some(LINE_H)),
                    ),
            );
        });
    // A typed `!` opens shell mode and leaves the text.
    if composer.input.enter_shell(&mut composer.text)
        && let Some(caret) = dictation_caret(ui.ctx(), cs)
    {
        place_caret(ui.ctx(), editor_id, caret.saturating_sub(1));
        ui.ctx().request_repaint();
    }
    y += eh + WRAP_GAP;

    // Toolbar.
    let bar = Rect::from_min_size(
        pos2(card.left() + 1.0, y),
        vec2(card.width() - 2.0, CONTROLS_H),
    );
    toolbar(ui, s, t, bar, workspace_id, cs, running);
    decor::resize(ui, s, t, card, eh);
    decor::drop_target(ui, t, card);
    if (editing || s.voice.controller.session() == Some(cs))
        && let Some(draft) = s.composers.get(cs)
        && let Some(range) = dictation_range(ui.ctx(), editor_id, &draft.text, editing)
    {
        s.voice.controller.follow_selection(cs, range);
    }
    if steer_pressed {
        s.act(Action::Steer {
            workspace_id: workspace_id.into(),
            chat_session_id: cs.into(),
        });
    } else if send_pressed && (shell || !preparing) {
        s.act(Action::Send {
            workspace_id: workspace_id.to_string(),
            chat_session_id: cs.to_string(),
        });
    }
    // Focus the editor when a session opens with nothing else focused.
    if ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none())
        && !leaving
        && s.palette.is_none()
        && s.finder.is_none()
        && s.new_workspace.is_none()
        && s.agents.rollback.is_none()
        && !s.agents.prompts.contains_key(cs)
    {
        ui.memory_mut(|m| m.request_focus(editor_id));
    }
}

/// A toggle chip as the composer's 28px toolbar pill: pill radius, 12px
/// padding inside a 1px `--border-subtle`, `--text-muted`; on = 10% text
/// wash, no border, `--text-primary`.
#[allow(clippy::too_many_arguments)]
fn chip(
    ui: &mut Ui,
    t: &ThemeTokens,
    x: f32,
    cy: f32,
    glyph: Option<&str>,
    label: &str,
    on: bool,
    chevron: bool,
    max_width: f32,
) -> (Response, f32) {
    let font = sans(Type::Caption.size(), Weight::Medium);
    let icon_w = if glyph.is_some() { 14.0 + 4.0 } else { 0.0 };
    let text_width = max_width - 26. - icon_w - if chevron { 18. } else { 0. };
    let g = crate::ui::primitives::truncated(ui, label, font, t.c.text_muted, text_width);
    let w = 13.0 + icon_w + g.size().x + if chevron { 4.0 + 14.0 } else { 0.0 } + 13.0;
    let rect = Rect::from_min_size(pos2(x, cy - 14.0), vec2(w, 28.0));
    let resp = ui
        .interact(rect, ui.scope_id().with(("chip", label)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = resp.hovered();
    let (bg, fg, border) = if on {
        (text_wash(t, 0.10), t.c.text_primary, Color32::TRANSPARENT)
    } else if hovered {
        (t.c.hover_bg, t.c.text_primary, t.c.border_subtle)
    } else {
        (Color32::TRANSPARENT, t.c.text_muted, t.c.border_subtle)
    };
    let p = ui.painter();
    p.rect(
        rect,
        radius(999.0),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    if let Some(glyph) = glyph {
        icons::paint(
            p,
            Rect::from_min_size(pos2(rect.left() + 13.0, cy - 7.0), Vec2::splat(14.0)),
            glyph,
            fg,
        );
    }
    let tx = rect.left() + 13.0 + icon_w;
    let gw = g.size().x;
    p.galley(pos2(tx, cy - g.size().y / 2.0), g, fg);
    if chevron {
        icons::paint(
            p,
            Rect::from_min_size(pos2(tx + gw + 4.0, cy - 7.0), Vec2::splat(14.0)),
            "chevron-down",
            fg.gamma_multiply(0.6),
        );
    }
    (resp, w)
}

/// A bordered square button (attach 28px radius-lg, voice 32px
/// radius-md): `--hover-bg-subtle`, 1px `--divider`, `--text-muted`.
fn square(ui: &mut Ui, t: &ThemeTokens, rect: Rect, glyph: &str, r: f32, key: &str) -> Response {
    let resp = ui
        .interact(rect, ui.scope_id().with(key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let (bg, fg) = if resp.hovered() {
        (t.c.hover_bg, t.c.text_primary)
    } else {
        (t.c.hover_bg_subtle, t.c.text_muted)
    };
    ui.painter().rect(
        rect,
        radius(r),
        bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        glyph,
        fg,
    );
    resp
}

/// The mic: idle like [`square`]; a pulsing border while listening; a
/// transcribing state while the final transcript is pending.
fn mic_button(ui: &mut Ui, s: &AppState, t: &ThemeTokens, rect: Rect, cs: &str) -> Response {
    use crate::backend::voice::controller::Indicator;
    let state = s.voice.indicator(cs);
    let name = tr(
        "chat",
        match state {
            Indicator::Idle => "voice_input",
            Indicator::Starting => "voice_cancel",
            Indicator::Listening => "voice_stop",
            Indicator::Finishing => "voice_discard",
        },
    );
    let mut hover = match state {
        Indicator::Idle | Indicator::Listening => hotkey::label(s, name, "voice.toggle"),
        Indicator::Starting | Indicator::Finishing => name.to_string(),
    };
    if state == Indicator::Idle
        && let Some(e) = s.voice.controller.error()
    {
        hover = format!("{hover}\n\n{e}");
    }
    if state == Indicator::Idle {
        let resp = square(ui, t, rect, "voice", t.radii.md, "composer-mic");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        return resp.control_hint(hover);
    }
    let resp = ui
        .interact(rect, ui.scope_id().with("composer-mic"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .control_hint(hover);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let a = t.c.accent_primary;
    let (bg, border, fg) = if state == Indicator::Finishing {
        (t.c.surface_raised, t.c.status_running, t.c.text_primary)
    } else {
        // 0.55 border alpha while recording, breathing 0.3-0.8.
        let breathes = state == Indicator::Listening && !crate::theme::motion::still(ui.ctx());
        let k = if breathes {
            let phase = (ui.input(|i| i.time) * std::f64::consts::TAU / 1.4).sin() as f32;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
            0.55 + 0.25 * phase
        } else {
            0.55
        };
        (
            Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), 36),
            Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), (k * 255.0) as u8),
            a,
        )
    };
    ui.painter().rect(
        rect,
        radius(t.radii.md),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        "voice",
        fg,
    );
    resp
}

/// What dictation is doing, left of the mic. Returns the right edge left
/// for what comes before it.
fn voice_status(ui: &Ui, s: &AppState, t: &ThemeTokens, cs: &str, bar: Rect, rx: f32) -> f32 {
    use crate::backend::voice::controller::Indicator;
    let text = match s.voice.indicator(cs) {
        Indicator::Starting => tr("chat", "voice_starting").to_string(),
        Indicator::Finishing => crate::i18n::tf(
            "chat",
            "voice_transcribing_with",
            &[("provider", &s.voice.provider_name())],
        ),
        Indicator::Idle | Indicator::Listening => return rx,
    };
    let room = (rx - bar.left()) / 2.;
    let galley = crate::ui::primitives::truncated(
        ui,
        &text,
        sans(Type::Caption.size(), Weight::Regular),
        t.c.text_muted,
        room.max(1.),
    );
    let size = galley.size();
    let at = pos2(rx - size.x, bar.center().y - size.y / 2.);
    ui.painter().galley(at, galley, t.c.text_muted);
    ui.interact(
        Rect::from_min_size(at, size),
        ui.scope_id().with("voice-status"),
        Sense::hover(),
    )
    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    at.x - 6.
}

/// How far in the right group reaches: the left edge of send / mic, of the
/// context meter and of the token count.
#[derive(Clone, Copy, PartialEq)]
struct RightEdges {
    rx: f32,
    meter: Option<f32>,
    usage: Option<f32>,
}

/// Left to right, so Tab walks the bar as it reads. The left group is clipped
/// to the room the right one took last pass.
fn toolbar(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    bar: Rect,
    workspace_id: &str,
    cs: &str,
    running: bool,
) {
    let id = Id::unique(("composer-toolbar-right", cs));
    let known = ui.data(|d| d.get_temp::<RightEdges>(id));
    let edges = known.unwrap_or(RightEdges {
        rx: bar.right() - 10.0,
        meter: None,
        usage: None,
    });
    toolbar_left(ui, s, t, bar, workspace_id, cs, running, edges);
    let drawn = toolbar_right(ui, s, t, bar, workspace_id, cs, running);
    if known != Some(drawn) {
        ui.data_mut(|d| d.insert_temp(id, drawn));
        ui.ctx().request_discard("composer toolbar width");
    }
}

fn toolbar_right(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    bar: Rect,
    workspace_id: &str,
    cs: &str,
    running: bool,
) -> RightEdges {
    let cy = bar.center().y;
    let opts = s.composer(cs).options.clone();
    let mut rx = bar.right() - 10.0;
    let shell = s.composer(cs).input.shell;
    // Pills alone are a message.
    let empty = s.composer(cs).text.trim().is_empty()
        && s.composer(cs).attachments.is_empty()
        && s.documents.refs.get(cs).is_none_or(Vec::is_empty);
    if running {
        let room = Rect::from_min_max(bar.min, pos2(rx, bar.bottom()));
        rx -= stop::show(ui, s, t, room, workspace_id, cs, empty) + 6.0;
    } else {
        // Send: 32×32 `--accent-primary`, `--app-bg` glyph; 35% when
        // there is nothing to send.
        let preparing = s.environment.preparing(workspace_id) && !shell;
        let empty = empty || preparing;
        let send = Rect::from_min_size(pos2(rx - 32.0, cy - 16.0), Vec2::splat(32.0));
        let resp = ui
            .interact(
                send,
                ui.scope_id().with("composer-send"),
                // Disabled, so not a Tab stop.
                if empty {
                    Sense::hover()
                } else {
                    Sense::click()
                },
            )
            .control_hint(if preparing {
                crate::i18n::t("chat", "send_disabled_preparing_env")
            } else if shell {
                crate::i18n::t("chat", "run_shell_command")
            } else {
                "Send (Enter)"
            });
        let k = if empty { 0.35 } else { 1.0 };
        let bg = if resp.hovered() && !empty {
            t.c.accent_dim
        } else {
            t.c.accent_primary
        };
        if !empty {
            let glow = egui::Shadow {
                offset: [0, 2],
                blur: 8,
                spread: 0,
                color: Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 89),
            };
            ui.painter().add(glow.as_shape(send, radius(t.radii.md)));
        }
        // `filter: saturate(0.5)` over the faded button.
        let bg = if empty { decor::saturate(bg, 0.5) } else { bg };
        ui.painter()
            .rect_filled(send, radius(t.radii.md), bg.gamma_multiply(k));
        icons::paint(
            ui.painter(),
            Rect::from_center_size(send.center(), Vec2::splat(16.0)),
            "send",
            t.c.app_bg.gamma_multiply(k),
        );
        if resp.clicked() && !empty {
            s.act(Action::Send {
                workspace_id: workspace_id.to_string(),
                chat_session_id: cs.to_string(),
            });
        }
        rx = send.left() - 6.0;
    }
    // Composer dictation (`backend::voice`).
    let mic = Rect::from_min_size(pos2(rx - 32.0, cy - 16.0), Vec2::splat(32.0));
    // Off while the agent runs, unless it is already listening.
    let idle = s.voice.indicator(cs) == crate::backend::voice::controller::Indicator::Idle;
    let clicked = ui
        .scope(|ui| {
            if running && idle {
                ui.disable();
                ui.multiply_opacity(0.9);
            }
            mic_button(ui, s, t, mic, cs).clicked()
        })
        .inner;
    if clicked {
        let caret = dictation_caret(ui.ctx(), cs);
        s.act(Action::Voice(crate::backend::voice::VoiceAction::Toggle {
            chat_session_id: cs.to_string(),
            caret,
        }));
    }
    rx = mic.left() - 6.0;
    rx = voice_status(ui, s, t, cs, bar, rx);
    rx = voice_meter::show(ui, s, t, cs, bar, rx).map_or(rx, |left| left - 6.0);
    // A 28px pill of context cells + the used percentage.
    let models = s.agents.models();
    let current =
        super::model_picker::find(&models, opts.model.as_deref(), opts.backend_id.as_deref());
    let reading = meter::Meter::new(
        s.agents.context_tokens.get(cs),
        current.map(|m| m.context_tokens),
    );
    let meter_left = reading.and_then(|meter| meter.show(ui, s, t, cs, bar, rx));
    usage::poll(ui, s, workspace_id, cs, &opts);
    let usage_left = usage::indicator(
        ui,
        &mut s.usage.session,
        t,
        cs,
        bar,
        meter_left.map_or(rx, |l| l - 6.),
    );
    RightEdges {
        rx,
        meter: meter_left,
        usage: usage_left,
    }
}

#[allow(clippy::too_many_arguments)]
fn toolbar_left(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    bar: Rect,
    workspace_id: &str,
    cs: &str,
    running: bool,
    edges: RightEdges,
) {
    let cy = bar.center().y;
    let opts = s.composer(cs).options.clone();
    let RightEdges {
        rx,
        meter: meter_left,
        usage: usage_left,
    } = edges;
    let models = s.agents.models();
    let current =
        super::model_picker::find(&models, opts.model.as_deref(), opts.backend_id.as_deref());
    let reading = meter::Meter::new(
        s.agents.context_tokens.get(cs),
        current.map(|m| m.context_tokens),
    );

    // Left group: attach, then the toolbar chips (gap 6), clipped short of
    // the right group so a narrow card (the document pane open) never overlaps
    // the two.
    let mut left = ui.new_child(egui::UiBuilder::new().max_rect(bar));
    left.set_clip_rect(
        Rect::from_min_max(
            bar.min,
            pos2(usage_left.or(meter_left).unwrap_or(rx) - 6.0, bar.max.y),
        )
        .intersect(ui.clip_rect()),
    );
    // The model, plan and thinking stay as they are for the turn.
    let mut fixed = left.new_child(egui::UiBuilder::new().id_salt("turn").max_rect(bar));
    fixed.set_clip_rect(left.clip_rect());
    if running {
        fixed.disable();
    }
    let mut x = bar.left() + 10.0;
    let attach = Rect::from_min_size(pos2(x, cy - 14.0), Vec2::splat(28.0));
    let attach_resp = square(&mut left, t, attach, "add", t.radii.lg, "composer-attach")
        .control_hint(crate::i18n::t("chat", "add_files_connectors"));
    attach::show(&attach_resp, s, t, workspace_id, cs);
    x = attach.right() + 4.0 + 2.0;
    let model = current
        .map(|m| m.label.clone())
        .or_else(|| {
            opts.model
                .as_deref()
                .map(|m| super::tabs::model_label(m).unwrap_or(m).to_string())
        })
        .unwrap_or_else(|| "Default".to_string());
    // The left group can always reach every model and reasoning control,
    // even when the strip narrows while a prompt is open.
    let caps = current.map(|m| m.caps).unwrap_or_default();
    let mut menu = overflow::Menu::for_model(s, &opts, caps.fast);
    menu.active |= s.agents.remote_controls.contains_key(cs);
    let room = left.clip_rect().right() - x;
    let plan = crate::i18n::word!("chat", "plan_chip");
    let plan_width = left
        .painter()
        .layout_no_wrap(
            plan.into(),
            sans(Type::Caption.size(), Weight::Medium),
            t.c.text_muted,
        )
        .size()
        .x
        + 44.;
    // The flags button and, with it, the "…" menu.
    let tail = 36. + if menu.visible() { 38. } else { 0. };
    let full_controls = 6. + plan_width + 6. + 36. + tail;
    let account = account::current(s, workspace_id, opts.backend_id.as_deref());
    let spare = room - full_controls - 106.;
    let reserve = account::reservation(&left, account.as_deref(), spare);
    let compact = spare < 0. || reserve.is_none();
    let model_width = room
        - if compact {
            34.
        } else {
            full_controls + reserve.unwrap_or_default()
        };
    let (resp, w) = if model_width < 78. {
        let r = Rect::from_min_size(pos2(x, cy - 14.), Vec2::splat(28.));
        (
            square(&mut fixed, t, r, "generate", t.radii.lg, "composer-model"),
            28.,
        )
    } else {
        chip(
            &mut fixed,
            t,
            x,
            cy,
            (model_width >= 106.).then_some("generate"),
            &model,
            false,
            true,
            model_width,
        )
    };
    let extra = current.is_some_and(|m| m.extra_usage());
    let key = if extra {
        "change_model_extra_usage"
    } else {
        "change_model"
    };
    if extra {
        let mark = Rect::from_center_size(pos2(x + w - 2., cy - 12.), Vec2::splat(12.));
        icons::paint(fixed.painter(), mark, "cost", t.c.accent_warning);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &model));
    let resp = resp.control_hint(format!("{model}\n{}", tr("chat", key)));
    if !running && let Some(m) = super::model_picker::popup(cs, &resp, t, &models, current) {
        set_model(s, cs, &m);
    }
    x += w + 6.0;
    if !compact {
        if let (Some(label), Some(width)) = (account.as_deref(), reserve) {
            let rect = Rect::from_min_size(pos2(x, cy - 14.), vec2(width, 28.));
            x += account::pill(&mut left, s, t, workspace_id, cs, label, rect);
        }
        let (resp, w) = chip(
            &mut fixed,
            t,
            x,
            cy,
            Some("docs"),
            plan,
            opts.plan_mode,
            false,
            plan_width,
        );
        let key = if opts.plan_mode {
            "plan_mode_disable"
        } else {
            "plan_mode_enable"
        };
        let tip = hotkey::label(s, tr("chat", key), "global.toggle-plan-mode");
        resp.widget_info(|| {
            let on = opts.plan_mode;
            egui::WidgetInfo::selected(egui::Role::Button, true, on, plan)
        });
        if resp.control_hint(tip).clicked() {
            toggle_plan(s, cs);
        }
        x += w + 6.0;
    }
    let trace = show_thinking(s, cs);
    // Codex and Antigravity have no "auto": they start on high.
    if reasoning::Variant::of(current) != reasoning::Variant::Claude {
        let level = reasoning::normalized(current, opts.effort.as_deref());
        if opts.effort.as_deref() != Some(level) {
            s.composer(cs).options.effort = Some(level.into());
        }
    }
    let controls = reasoning::Reasoning::new(current, opts.thinking, trace)
        .effort(current, opts.effort.as_deref());
    let right = left.clip_rect().right() - tail;
    let reasoning = if compact {
        let r = Rect::from_min_size(pos2(x, cy - 14.), Vec2::splat(28.));
        let more = square(&mut left, t, r, "more", t.radii.lg, "composer-more");
        if opts.plan_mode || menu.active {
            left.painter()
                .circle_filled(r.right_top() + vec2(-3., 3.), 3., t.c.accent_primary);
        }
        more
    } else {
        controls.pill(&mut fixed, t, x, right, cy)
    };
    let end = reasoning.rect.right();
    let reasoning = reasoning.control_hint(if compact {
        crate::i18n::t("chat", "overflow_more_options")
    } else {
        controls.tip()
    });
    let menu_rows = |ui: &mut Ui, s: &mut AppState, short| {
        if compact {
            if let Some(label) = account.as_deref() {
                account::compact(ui, s, t, workspace_id, cs, label);
            }
            if usage_left.is_none() {
                usage::overflow(ui, &mut s.usage.session, t, cs);
            }
            if meter_left.is_none()
                && let Some(m) = reading
            {
                egui::CollapsingHeader::new(m.caption())
                    .id_salt(("meter-details", cs))
                    .show(ui, |ui| m.details(ui, s, t, cs));
                ui.separator();
            }
            let plan = egui::Button::selectable(opts.plan_mode, "Plan mode");
            if ui.add_enabled(!running, plan).clicked() {
                toggle_plan(s, cs);
                ui.close();
            }
            menu.rows(ui, s, t, cs);
            ui.separator();
        }
        ui.add_enabled_ui(!running, |ui| controls.rows(ui, s, t, cs, short));
    };
    if compact || !running {
        overflow::reasoning_menu(&reasoning, t, compact, |ui, short| menu_rows(ui, s, short));
    }
    let review = s.factory.review_sessions.contains(cs);
    let end = end + crate::views::factory::review_level::show(&mut left, t, end + 6., cy, review);
    if compact {
        return;
    }
    let x = end + 6.;
    let x = x + flags::show(&mut left, s, t, workspace_id, x, cy) + 6.;
    if menu.visible() {
        let more = overflow::trigger(&mut left, t, x, cy, menu.active)
            .control_hint(crate::i18n::t("chat", "overflow_more_options"));
        egui::Popup::menu(&more)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::TOP_START)
            .gap(8.)
            .frame(overflow::Menu::frame(t))
            .show(|ui| menu.rows(ui, s, t, cs));
    }
}

pub(super) fn show_thinking(s: &AppState, cs: &str) -> bool {
    s.settings
        .get(&format!("show_thinking:{cs}"))
        .filter(|v| !v.is_empty())
        .or_else(|| s.settings.get("default_show_thinking"))
        .is_some_and(|v| v == "true")
}

#[cfg(test)]
mod tests {
    #[test]
    fn leaving_the_terminal_by_key_asks_for_the_composer() {
        let ctx = egui::Context::default();
        let mut s = crate::state::AppState {
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        let asked = || {
            ctx.data(|d| {
                d.get_temp::<super::RefocusRequest>(egui::Id::unique(super::REFOCUS))
                    .map(|r| r.workspace_id)
            })
        };
        let cmd = crate::keymap::ShellCmd::TerminalFocusChat;
        super::refocus_after(&ctx, &s, &cmd);
        assert_eq!(asked(), None);
        s.panes.insert("w".into(), crate::state::Pane::Terminal);
        super::refocus_after(&ctx, &s, &cmd);
        assert_eq!(asked().as_deref(), Some("w"));
    }

    use super::*;

    #[test]
    fn dictation_preserves_a_highlight_across_mic_focus_but_never_over_a_new_edit() {
        use egui::text::{CCursor, CCursorRange};
        let ctx = egui::Context::default();
        let id = editor_id("a");
        let set = |range| {
            let mut state = egui::text_edit::TextEditState::default();
            state.cursor.set_char_range(Some(range));
            state.store(&ctx, id);
        };
        set(CCursorRange::two(CCursor::new(17), CCursor::new(12)));
        assert_eq!(
            dictation_range(&ctx, id, "Replace old words", true),
            Some(12..17)
        );
        set(CCursorRange::one(CCursor::new(12)));
        assert_eq!(
            dictation_range(&ctx, id, "Replace old words", false),
            Some(12..17)
        );
        assert_eq!(
            dictation_range(&ctx, id, "Replace old lines", false),
            Some(12..12)
        );
        set(CCursorRange::two(CCursor::new(12), CCursor::new(17)));
        assert_eq!(
            dictation_range(&ctx, id, "Replace old lines", true),
            Some(12..17)
        );
        set(CCursorRange::one(CCursor::new(3)));
        assert_eq!(
            dictation_range(&ctx, id, "Replace old lines", true),
            Some(3..3)
        );
        assert_eq!(
            dictation_range(&ctx, id, "Replace old lines", false),
            Some(3..3)
        );
    }

    #[test]
    fn switching_models_drops_the_cards_the_old_one_raised() {
        let mut s = AppState::default();
        let prompt = crate::backend::PromptInfo {
            tool_use_id: "t".into(),
            tool_name: "AskUserQuestion".into(),
            via_mcp: false,
            kind: crate::backend::PromptKind::Question,
            input: serde_json::Value::Null,
        };
        s.composer("a").options.model = Some("opus".into());
        s.agents.add_prompt("w".into(), "a".into(), prompt);
        let pick = |id: &str| super::super::model_picker::PickerModel {
            id: id.into(),
            label: id.into(),
            group: String::new(),
            backend_id: None,
            legacy: false,
            caps: Default::default(),
            context_tokens: 0,
        };
        set_model(&mut s, "a", &pick("opus"));
        assert!(s.agents.prompts.contains_key("a"));
        set_model(&mut s, "a", &pick("sonnet"));
        assert!(!s.agents.prompts.contains_key("a"));
    }

    #[test]
    fn trace_visibility_respects_session_overrides() {
        let mut s = AppState::default();
        assert!(!show_thinking(&s, "a"));
        s.settings
            .insert("default_show_thinking".into(), "true".into());
        s.settings.insert("show_thinking:a".into(), "false".into());
        assert!(!show_thinking(&s, "a"));
        assert!(show_thinking(&s, "b"));
    }

    #[test]
    fn editor_grows_and_clamps() {
        assert_eq!(editor_h(1, 52.), MIN_EDITOR_H);
        assert!(editor_h(4, 52.) > MIN_EDITOR_H);
        assert_eq!(editor_h(41, 52.), MAX_EDITOR_H);
    }

    /// A dialog with no field of its own must not leave typing and Enter
    /// going to the draft behind it.
    type Frame<'a> = dyn FnMut(&mut AppState, bool, Vec<egui::Event>) + 'a;

    /// The composer on its own, a frame at a time, optionally behind a dialog.
    fn drive(run: impl FnOnce(&egui::Context, &mut Frame<'_>)) {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let tokens = themes.get(crate::theme::DEFAULT_DARK);
        let appearance = crate::theme::Appearance::default();
        let db = std::path::PathBuf::new();
        let cx = Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.0,
            },
            themes: &themes,
            appearance: &appearance,
            db_path: &db,
            version: "test",
        };
        let mut frame = |s: &mut AppState, dialog: bool, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(900., 700.))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let layout = measure(ui, s, cx.t, "w", "cs");
                show(ui, s, &cx, "w", "cs", layout);
                if dialog {
                    crate::ui::modal::new(Id::unique("over")).show(ui.ctx(), |ui| {
                        ui.label("Remove?");
                    });
                }
            });
            out.textures_delta.clear();
        };
        run(&ctx, &mut frame);
    }

    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn typed(v: &str) -> Vec<egui::Event> {
        vec![egui::Event::Text(v.into())]
    }

    #[test]
    fn tab_leaves_the_draft_without_typing_into_it() {
        drive(|ctx, frame| {
            let mut s = AppState::default();
            for events in [vec![], vec![], typed("a")] {
                frame(&mut s, false, events);
            }
            let editor = ctx.memory(|m| m.focused());
            for events in [vec![key(Key::Tab)], vec![], vec![]] {
                frame(&mut s, false, events);
            }
            assert_eq!(s.composer("cs").text, "a");
            assert_ne!(ctx.memory(|m| m.focused()), editor);
        });
    }

    #[test]
    fn the_composer_keeps_no_keys_while_a_dialog_is_open() {
        drive(|_, frame| {
            let mut s = AppState::default();
            for events in [vec![], vec![], typed("a")] {
                frame(&mut s, false, events);
            }
            assert_eq!(s.composer("cs").text, "a");
            for events in [vec![], vec![], typed("leak"), vec![key(Key::Enter)]] {
                frame(&mut s, true, events);
            }
            assert_eq!(s.composer("cs").text, "a");
            let sent = |c: &crate::backend::Command| {
                matches!(c, crate::backend::Command::SendMessage { .. })
            };
            assert!(!s.outbox.iter().any(sent));
            // Closed again, the draft takes the keyboard back.
            for events in [vec![], vec![], vec![], typed("b")] {
                frame(&mut s, false, events);
            }
            assert_eq!(s.composer("cs").text, "ab");
        });
    }
}
