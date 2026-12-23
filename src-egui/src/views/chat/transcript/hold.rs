//! Opening a row at the end of the chat must not scroll the row away: the
//! view otherwise keeps to the new bottom.

use egui::{Id, Ui};

fn key() -> Id {
    Id::unique("transcript-hold")
}

/// A row is about to change height because of a click in it.
pub(in crate::views::chat) fn hold(ui: &Ui) {
    let ctx = ui.ctx();
    // The new height is drawn next frame and measured the one after.
    let until = ctx.cumulative_frame_nr() + 3;
    ctx.data_mut(|d| d.insert_temp(key(), until));
    ctx.request_repaint();
}

pub(super) fn held(ui: &Ui) -> bool {
    let now = ui.ctx().cumulative_frame_nr();
    let held = ui
        .data(|d| d.get_temp::<u64>(key()))
        .is_some_and(|until| now <= until);
    if held {
        ui.ctx().request_repaint();
    }
    held
}
