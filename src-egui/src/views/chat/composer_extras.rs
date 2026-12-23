//! Composer add-ons: the slash-command autocomplete popup and the scrolling strip.

use egui::{Id, Rect, Sense, Ui, vec2};

use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;

/// Clip interaction as well as paint. A scrolled row must not cover
/// the editor, a permission button, or controls in the other strip.
pub(super) fn strip(
    ui: &mut Ui,
    id: Id,
    rect: Rect,
    natural: f32,
    draw: impl FnOnce(&mut Ui, Rect),
) {
    if natural <= rect.height() + 0.5 {
        draw(ui, rect);
        return;
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .min_scrolled_height(1.)
        .max_height(rect.height())
        .show(&mut child, |ui| {
            let (content, _) = ui.allocate_exact_size(vec2(rect.width(), natural), Sense::hover());
            draw(ui, content);
        });
}

// ---------------------------------------------------------------------------
// Slash commands
// ---------------------------------------------------------------------------

pub fn slash_popup(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    card: Rect,
    workspace_id: &str,
    cs: &str,
    focused: bool,
) -> bool {
    let Some(composer) = s.composers.get_mut(cs).filter(|_| focused) else {
        return false;
    };
    let commands = crate::state_send::slash::registry::commands(
        &s.agents,
        workspace_id,
        cs,
        composer.options.backend_id.as_deref(),
    );
    use crate::ui::slash::{Mode, Pick};
    let pick = composer.slash.show(
        ui,
        t,
        card,
        super::composer::editor_id(cs),
        commands,
        &mut composer.text,
        Mode::Chat,
    );
    if pick == Pick::Send {
        s.act(Action::Send {
            workspace_id: workspace_id.to_owned(),
            chat_session_id: cs.to_owned(),
        });
    }
    pick != Pick::Idle
}
