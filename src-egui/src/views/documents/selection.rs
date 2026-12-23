//! "Ask about this" for text selected in a document. egui reports a label
//! selection only when it settles, as an output command, so the shell hands
//! that to [`settled`] and the reader picks it up on the next frame.

use egui::{Context, Id, Rect};

/// Longest quote accepted, in UTF-16 units.
const MAX_QUOTE: usize = 2000;

fn latest() -> Id {
    Id::unique("document-selection-settled")
}

/// A label or text selection settled somewhere in the window.
pub(crate) fn settled(ctx: &Context, text: &str) {
    ctx.data_mut(|d| {
        let (seq, _) = d.get_temp::<(u64, String)>(latest()).unwrap_or_default();
        d.insert_temp(latest(), (seq + 1, text.to_owned()));
    });
    ctx.request_repaint();
}

/// One reader's selection.
#[derive(Debug, Clone, Default)]
struct Selected {
    /// The document and version it was made in.
    key: (String, u32),
    seen: u64,
    /// The last press was inside this document's body.
    armed: bool,
    quote: Option<String>,
}

/// The text selected in `body`. It survives presses elsewhere (the footer's
/// buttons) and is dropped by a new press in the body, Escape, or another
/// document or version.
pub(super) fn track(ctx: &Context, slot: Id, key: (&str, u32), body: Rect) -> Option<String> {
    let (seq, text) = ctx
        .data(|d| d.get_temp::<(u64, String)>(latest()))
        .unwrap_or_default();
    let mut sel = ctx
        .data(|d| d.get_temp::<Selected>(slot))
        .unwrap_or_default();
    if sel.key.0 != key.0 || sel.key.1 != key.1 {
        sel = Selected {
            key: (key.0.to_owned(), key.1),
            seen: seq,
            ..Default::default()
        };
    }
    let (pressed, at, escape) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.interact_pos(),
            i.key_pressed(egui::Key::Escape),
        )
    });
    if pressed {
        sel.armed = at.is_some_and(|p| body.contains(p));
    }
    if (pressed && sel.armed) || escape {
        sel.quote = None;
    }
    if seq != sel.seen {
        sel.seen = seq;
        if sel.armed && !text.trim().is_empty() && text.encode_utf16().count() <= MAX_QUOTE {
            sel.quote = Some(text);
        }
    }
    let quote = sel.quote.clone();
    ctx.data_mut(|d| d.insert_temp(slot, sel));
    quote
}

/// The selection last [`report`]ed for this document version.
pub(super) fn reported(ctx: &Context, slot: Id, key: (&str, u32)) -> Option<String> {
    let sel = ctx.data(|d| d.get_temp::<Selected>(slot))?;
    (sel.key.0 == key.0 && sel.key.1 == key.1)
        .then_some(sel.quote)
        .flatten()
}

/// What the document's own page reports as selected (`webview`). Empty
/// text means the selection is gone.
pub(super) fn report(ctx: &Context, slot: Id, key: (&str, u32), text: String) {
    ctx.data_mut(|d| {
        let sel = d.get_temp_mut_or_default::<Selected>(slot);
        sel.key = (key.0.to_owned(), key.1);
        sel.quote = Some(text).filter(|t| !t.trim().is_empty());
    });
}

pub(super) fn clear(ctx: &Context, slot: Id) {
    ctx.data_mut(|d| d.remove::<Selected>(slot));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, pos2, vec2};

    #[test]
    fn a_selection_made_in_the_body_is_kept_until_the_next_press_there() {
        let ctx = Context::default();
        let body = Rect::from_min_size(Pos2::ZERO, vec2(100., 100.));
        let slot = Id::unique("slot");
        let frame = |events: Vec<Event>, version| {
            let mut got = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| got = track(ui.ctx(), slot, ("d", version), body),
            );
            out.textures_delta.clear();
            got
        };
        let click = |pos: Pos2| {
            [true, false]
                .map(|pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                })
                .to_vec()
        };
        frame(vec![], 1);
        frame(click(pos2(10., 10.)), 1);
        settled(&ctx, "picked");
        assert_eq!(frame(vec![], 1).as_deref(), Some("picked"));
        // The footer's buttons sit outside the body.
        assert_eq!(frame(click(pos2(10., 150.)), 1).as_deref(), Some("picked"));
        // A selection made elsewhere (the composer) is not the document's.
        settled(&ctx, "elsewhere");
        assert_eq!(frame(vec![], 1).as_deref(), Some("picked"));
        assert_eq!(frame(click(pos2(20., 20.)), 1), None);
        settled(&ctx, "again");
        assert_eq!(frame(vec![], 1).as_deref(), Some("again"));
        assert_eq!(frame(vec![], 2), None);
    }
}
