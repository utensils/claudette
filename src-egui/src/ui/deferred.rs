//! A side panel whose body is drawn after the central panel. egui walks Tab in
//! the order widgets are laid out and side panels have to come first, so this
//! is how the right-hand panes follow the chat.

use egui::{Rect, Ui, UiBuilder};

/// The room a panel took, waiting for its content.
#[derive(Clone, Copy)]
pub struct Body {
    rect: Rect,
    clip: Rect,
}

/// In the panel's closure: keep its size and draw nothing yet.
pub fn reserve(ui: &mut Ui) -> Body {
    let rect = ui.max_rect();
    ui.expand_to_include_rect(rect);
    Body {
        rect,
        clip: ui.clip_rect(),
    }
}

/// After the central panel: draw into the reserved room.
pub fn draw(ui: &mut Ui, id: &str, body: Body, add: impl FnOnce(&mut Ui)) {
    let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(body.rect));
    child.set_clip_rect(body.clip);
    add(&mut child);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{CentralPanel, Context, Event, Key, Modifiers, Panel, RawInput};

    #[test]
    fn tab_reaches_a_deferred_panel_after_the_centre() {
        let ctx = Context::default();
        let mut seen = Vec::new();
        for _ in 0..8 {
            let mut names = Vec::new();
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Default::default(),
                    egui::vec2(900., 600.),
                )),
                events: vec![Event::Key {
                    key: Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let mut button = |ui: &mut Ui, name: &'static str| {
                    let response = ui.button(name);
                    names.push((response.id, name));
                };
                Panel::left("l").show(ui, |ui| button(ui, "left"));
                let body = Panel::right("r").show(ui, reserve).inner;
                CentralPanel::default().show(ui, |ui| button(ui, "centre"));
                draw(ui, "r", body, |ui| button(ui, "right"));
            });
            out.textures_delta.clear();
            let focused = ctx.memory(|m| m.focused());
            seen.extend(names.iter().find(|n| Some(n.0) == focused).map(|n| n.1));
        }
        let from = seen.iter().position(|n| *n == "left").unwrap();
        assert_eq!(seen[from..from + 3], ["left", "centre", "right"]);
    }
}
