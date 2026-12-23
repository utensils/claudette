//! `:focus-visible` for every Tab stop: a painted widget that draws no ring
//! of its own still shows where the keyboard is.

use egui::{Context, Id, Rect};

use super::primitives::paint_focus_ring;
use crate::theme::ThemeTokens;

/// Where `paint_focus_ring` drew this pass.
fn drawn_id() -> Id {
    Id::unique("focus-ring-drawn")
}

/// Note a ring a widget drew itself, so it is not drawn twice.
pub(crate) fn drawn(ctx: &Context, rect: Rect) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(drawn_id(), (pass, rect)));
}

fn by_pointer() -> Id {
    Id::unique("focus-by-pointer")
}

/// `:focus-visible`: the last navigation press was a key's, not the pointer's.
pub(crate) fn visible(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(by_pointer())) == Some(false)
}

fn is_nav_key(key: egui::Key, m: egui::Modifiers) -> bool {
    if m.command || m.ctrl || m.alt {
        return false;
    }
    matches!(
        key,
        egui::Key::Tab
            | egui::Key::ArrowLeft
            | egui::Key::ArrowRight
            | egui::Key::ArrowUp
            | egui::Key::ArrowDown
            | egui::Key::Home
            | egui::Key::End
            | egui::Key::PageUp
            | egui::Key::PageDown
            | egui::Key::Enter
            | egui::Key::Space
    )
}

/// A resize handle: egui's panels make theirs focusable, which Tab should
/// pass over.
fn is_handle(rect: Rect) -> bool {
    (rect.width() <= 8.0 && rect.height() > 100.0) || (rect.height() <= 8.0 && rect.width() > 100.0)
}

/// Update `:focus-visible` from this frame's input events: a click focuses
/// without a ring; only unmodified keyboard navigation brings it back (never
/// Cmd/Ctrl shortcuts).
fn track_modality(ctx: &Context) {
    let last = ctx.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton { pressed: true, .. } => Some(true),
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if is_nav_key(*key, *modifiers) => Some(false),
            _ => None,
        })
    });
    if let Some(last) = last {
        ctx.data_mut(|d| d.insert_temp(by_pointer(), last));
    }
}

/// Before layout: track focus modality, scroll focused off-screen widgets into
/// view, and carry focus on past resize handles.
pub fn before_layout(ctx: &Context) {
    track_modality(ctx);
    reveal(ctx);
    pass_handles(ctx);
}

/// Scroll to a widget the keyboard has just reached out of sight, through the
/// request egui already answers for screen readers.
fn reveal(ctx: &Context) {
    let seen = Id::unique("focus-revealed");
    let focused = ctx.memory(|m| m.focused());
    if ctx.data(|d| d.get_temp::<Option<Id>>(seen)) == Some(focused) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(seen, focused));
    let Some(resp) = focused.and_then(|id| ctx.read_response(id)) else {
        // Not laid out yet: look again next pass.
        ctx.data_mut(|d| d.remove::<Option<Id>>(seen));
        return;
    };
    let hidden = !resp.interact_rect.expand(0.5).contains_rect(resp.rect);
    if !visible(ctx) || !hidden {
        return;
    }
    let request = egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::ScrollIntoView,
        target_tree: egui::accesskit::TreeId::ROOT,
        target_node: resp.id.accesskit_id(),
        data: None,
    };
    ctx.input_mut(|i| i.events.push(egui::Event::AccessKitActionRequest(request)));
    ctx.request_repaint();
}

/// Carry the keyboard on past a resize handle, the way it was going.
fn pass_handles(ctx: &Context) {
    let back = Id::unique("focus-going-back");
    let tab = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed: true,
                modifiers,
                ..
            } => Some(modifiers.shift),
            _ => None,
        })
    });
    if let Some(shift) = tab {
        ctx.data_mut(|d| d.insert_temp(back, shift));
        return;
    }
    let focused = ctx.memory(|m| m.focused());
    let Some(resp) = focused.and_then(|id| ctx.read_response(id)) else {
        return;
    };
    if is_handle(resp.rect) {
        let shift = ctx.data(|d| d.get_temp::<bool>(back)).unwrap_or(false);
        let way = if shift {
            egui::FocusDirection::Previous
        } else {
            egui::FocusDirection::Next
        };
        ctx.memory_mut(|m| m.move_focus(way));
        ctx.request_repaint();
    }
}

/// Ring the focused widget, after everything has been laid out.
pub fn show(ctx: &Context, t: &ThemeTokens) {
    track_modality(ctx);
    if !visible(ctx) {
        return;
    }
    // Fields show focus on their own border.
    if ctx.text_edit_focused() {
        return;
    }
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let Some(resp) = ctx.read_response(focused) else {
        return;
    };
    let rect = resp.rect;
    if is_handle(rect) {
        ctx.request_repaint();
        return;
    }
    // Editors, terminals and lists take focus as a whole: no ring there.
    if rect.width() > 300.0 && rect.height() > 120.0 {
        return;
    }
    let pass = ctx.cumulative_pass_nr();
    let drawn = ctx.data(|d| d.get_temp::<(u64, Rect)>(drawn_id()));
    if drawn.is_some_and(|(p, r)| p == pass && r.intersects(rect)) {
        return;
    }
    let painter = ctx
        .layer_painter(resp.layer_id)
        .with_clip_rect(resp.interact_rect.expand(5.0));
    paint_focus_ring(&painter, rect, t.radii.md, t);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_painted_button_without_a_ring_gets_one() {
        let ctx = Context::default();
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let rings = |key: bool| {
            let events = key.then_some(egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let input = egui::RawInput {
                events: events.into_iter().collect(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.allocate_exact_size(egui::vec2(40.0, 20.0), egui::Sense::click());
                show(ui.ctx(), &t);
            });
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter(|s| {
                    matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == t.c.focus_ring)
                })
                .count()
        };
        assert_eq!(rings(false), 0);
        rings(true);
        assert_eq!(rings(false), 1);
        // A click keeps the focus and drops the ring.
        let click = egui::Event::PointerButton {
            pos: egui::pos2(2000.0, 2000.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let id = ctx.memory(|m| m.focused());
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![click],
                ..Default::default()
            },
            |ui| {
                ui.allocate_exact_size(egui::vec2(40.0, 20.0), egui::Sense::click());
                if let Some(id) = id {
                    ui.memory_mut(|m| m.request_focus(id));
                }
                show(ui.ctx(), &t);
            },
        );
        assert_eq!(rings(false), 0);
    }

    #[test]
    fn command_shortcuts_do_not_show_a_focus_ring() {
        let ctx = Context::default();
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let run = |events: Vec<egui::Event>, focus_btn: bool| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (_, resp) =
                        ui.allocate_exact_size(egui::vec2(40.0, 20.0), egui::Sense::click());
                    if focus_btn {
                        ui.memory_mut(|m| m.request_focus(resp.id));
                    }
                    show(ui.ctx(), &t);
                },
            );
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter(|s| {
                    matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == t.c.focus_ring)
                })
                .count()
        };
        // Pointer focus + Cmd+B shortcut must never illuminate `:focus-visible`.
        let cmd_b = egui::Event::Key {
            key: egui::Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        assert_eq!(run(vec![cmd_b], true), 0);
        // Holding Command alone must also leave the ring hidden.
        assert_eq!(
            run(
                vec![egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)],
                true
            ),
            0
        );
    }

    #[test]
    fn tabbing_past_the_fold_scrolls_to_the_focused_widget() {
        let ctx = Context::default();
        let mut focused_seen = None;
        for step in 0..70 {
            let events = (step % 4 == 0 && step < 60).then_some(egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Default::default(),
                    egui::vec2(300.0, 100.0),
                )),
                events: events.into_iter().collect(),
                time: Some(f64::from(step) * 0.5),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                before_layout(ui.ctx());
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for n in 0..30 {
                        let _ = ui.button(format!("row {n}"));
                    }
                });
            });
            out.textures_delta.clear();
            focused_seen = ctx
                .memory(|m| m.focused())
                .and_then(|id| ctx.read_response(id));
        }
        let response = focused_seen.expect("something is focused");
        assert!(response.rect.top() > 0.0, "{:?}", response.rect);
        assert!(response.rect.bottom() <= 100.0, "{:?}", response.rect);
    }
}
