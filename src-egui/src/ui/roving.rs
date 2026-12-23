//! One Tab stop for a row of choices (radio groups and tab lists): the
//! chosen one is reached by Tab, the arrows move the choice.

use egui::{EventFilter, Id, Key, Modifiers, Sense, Ui};

/// The sense of one choice: only the chosen one, or the one the arrows have
/// just reached, is a Tab stop.
pub fn sense(ui: &Ui, id: Id, chosen: bool) -> Sense {
    if chosen || ui.memory(|m| m.has_focus(id)) {
        Sense::click()
    } else {
        Sense::CLICK
    }
}

/// After the choices are drawn: the one an arrow key moved to, if the focus is
/// in this group.
pub fn arrows(ui: &Ui, ids: &[Id]) -> Option<usize> {
    let at = ids.iter().position(|id| ui.memory(|m| m.has_focus(*id)))?;
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            ids[at],
            EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            },
        )
    });
    let n = ids.len();
    let next = ui.input_mut(|i| {
        let mut key = |k| i.consume_key(Modifiers::NONE, k);
        if key(Key::ArrowRight) || key(Key::ArrowDown) {
            Some((at + 1) % n)
        } else if key(Key::ArrowLeft) || key(Key::ArrowUp) {
            Some((at + n - 1) % n)
        } else if key(Key::Home) {
            Some(0)
        } else if key(Key::End) {
            Some(n - 1)
        } else {
            None
        }
    })?;
    ui.memory_mut(|m| m.request_focus(ids[next]));
    ui.ctx().request_repaint();
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, RawInput, vec2};

    #[test]
    fn a_group_is_one_tab_stop_and_arrows_move_the_choice() {
        let ctx = Context::default();
        let mut chosen = 0;
        let mut stops = Vec::new();
        let ids = [Id::unique("a"), Id::unique("b"), Id::unique("c")];
        let frame = |key: Option<Key>, chosen: &mut usize| {
            let events = key.map(|key| Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            let input = RawInput {
                events: events.into_iter().collect(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                for (i, id) in ids.iter().enumerate() {
                    let (_, rect) = ui.allocate_space(vec2(20., 20.));
                    ui.interact(rect, *id, sense(ui, *id, i == *chosen));
                }
                let _ = ui.button("after");
                if let Some(next) = arrows(ui, &ids) {
                    *chosen = next;
                }
            });
            out.textures_delta.clear();
            ctx.memory(|m| m.focused())
        };
        for _ in 0..3 {
            frame(Some(Key::Tab), &mut chosen);
            stops.push(frame(None, &mut chosen));
        }
        assert_eq!(stops[0], Some(ids[0]));
        assert_ne!(stops[1], Some(ids[1]));
        assert_eq!(stops[2], Some(ids[0]));
        frame(Some(Key::ArrowRight), &mut chosen);
        assert_eq!(frame(None, &mut chosen), Some(ids[1]));
        assert_eq!(chosen, 1);
    }
}
