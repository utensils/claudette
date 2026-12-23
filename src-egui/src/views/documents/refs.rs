//! Pills for the references a sent user message carries: the transcript
//! parses the persisted text back into its typed part and its
//! `<claudette-document-ref>` / `<claudette-choice>` blocks, and shows the
//! composer's pills instead of the raw blocks. Clicking a document pill opens
//! it; the row has no `AppState`, so the click is queued in context memory
//! and drained by the app each frame.

use egui::{Id, Ui};

use crate::doc_refs::MessageRef;
use crate::theme::ThemeTokens;

/// A document, and the version a quote was taken from.
type Open = (String, Option<u32>);

fn outbox_id() -> Id {
    Id::unique("document-ref-open-requests")
}

/// The documents whose pill was clicked since the last call.
pub fn take_open_requests(ctx: &egui::Context) -> Vec<Open> {
    ctx.data_mut(|d| d.remove_temp::<Vec<Open>>(outbox_id()))
        .unwrap_or_default()
}

/// A wrapped row of read-only pills.
pub fn message_pills(
    ui: &mut Ui,
    t: &ThemeTokens,
    refs: &[MessageRef],
    message_id: &str,
    docs: &crate::views::chat::doc_card::Cards,
) {
    let clicked = crate::views::chat::composer::chips::sent(ui, t, refs, message_id, docs);
    if let Some(open) = clicked {
        ui.data_mut(|d| {
            d.get_temp_mut_or_default::<Vec<Open>>(outbox_id())
                .push(open)
        });
    }
}
