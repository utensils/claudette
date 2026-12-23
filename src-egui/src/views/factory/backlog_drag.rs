//! Drag to reorder the backlog; the arrows are its twin.

use egui::{CursorIcon, DragAndDrop, Id, Rect, Response, Sense, Stroke, Ui, UiBuilder};

use crate::theme::ThemeTokens;

#[derive(Clone)]
struct Dragged(String);

/// `order` with `id` moved in front of `before`, or to the end.
fn move_before(order: &[&str], id: &str, before: Option<&str>) -> Vec<String> {
    if before == Some(id) {
        return order.iter().map(|s| (*s).to_owned()).collect();
    }
    let mut out: Vec<String> = order
        .iter()
        .filter(|x| **x != id)
        .map(|s| (*s).to_owned())
        .collect();
    let at = before
        .and_then(|b| out.iter().position(|x| x == b))
        .unwrap_or(out.len());
    out.insert(at, id.to_owned());
    out
}

/// Draw one card as a drag source. It senses beneath its own contents, so
/// the title and links still take their clicks.
pub(super) fn card(ui: &mut Ui, id: &str, draw: impl FnOnce(&mut Ui)) -> Response {
    let resp = ui
        .scope_builder(
            UiBuilder::new()
                .scope_id(Id::unique(("backlog-drag", id)))
                .sense(Sense::drag()),
            draw,
        )
        .response;
    if resp.dragged() {
        ui.set_cursor_icon(CursorIcon::Grabbing);
    }
    resp.dnd_set_drag_payload(Dragged(id.to_owned()));
    resp
}

/// Draw the drop position; the new order once a card is dropped.
pub(super) fn drop_target(ui: &Ui, t: &ThemeTokens, cards: &[(&str, Rect)]) -> Option<Vec<String>> {
    let dragged = DragAndDrop::payload::<Dragged>(ui.ctx())?;
    let at = ui.input(|i| i.pointer.interact_pos())?;
    let column = cards.first()?.1.x_range();
    if !column.contains(at.x) || !cards.iter().any(|c| c.0 == dragged.0) {
        return None;
    }
    let before = cards.iter().find(|c| at.y < c.1.center().y);
    let y = match before {
        Some((_, r)) => r.top() - 4.0,
        None => cards.last()?.1.bottom() + 4.0,
    };
    ui.painter()
        .hline(column, y, Stroke::new(2.0, t.c.accent_primary));
    if !ui.input(|i| i.pointer.any_released()) {
        return None;
    }
    let order: Vec<&str> = cards.iter().map(|c| c.0).collect();
    let next = move_before(&order, &dragged.0, before.map(|c| c.0));
    (next != order).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, pos2, vec2};

    #[test]
    fn dropping_a_card_reorders_and_a_click_still_reaches_the_card() {
        let ctx = egui::Context::default();
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let ids = ["a", "b", "c"];
        let rect = |i: usize| Rect::from_min_size(pos2(0., i as f32 * 50.), vec2(100., 40.));
        let frame = |events: Vec<Event>| {
            let (mut order, mut clicked) = (None, false);
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut cards = Vec::new();
                    for (i, id) in ids.iter().enumerate() {
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect(i)), |ui| {
                            let resp = card(ui, id, |ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(100., 40.), Sense::hover());
                                if i == 0 {
                                    let title = Rect::from_min_size(r.min, vec2(20., 20.));
                                    clicked = ui
                                        .interact(title, Id::unique("title"), Sense::click())
                                        .clicked();
                                }
                            });
                            cards.push((*id, resp.rect));
                        });
                    }
                    order = drop_target(ui, &t, &cards);
                },
            );
            out.textures_delta.clear();
            (order, clicked)
        };
        let button = |pos: Pos2, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![]);
        frame(vec![Event::PointerMoved(pos2(15., 15.))]);
        frame(vec![button(pos2(15., 15.), true)]);
        assert!(frame(vec![button(pos2(15., 15.), false)]).1, "click");

        // "c" to the front.
        frame(vec![Event::PointerMoved(pos2(50., 110.))]);
        frame(vec![button(pos2(50., 110.), true)]);
        frame(vec![Event::PointerMoved(pos2(50., 60.))]);
        frame(vec![Event::PointerMoved(pos2(50., 5.))]);
        let (order, _) = frame(vec![button(pos2(50., 5.), false)]);
        assert_eq!(order.unwrap(), ["c", "a", "b"]);
    }
}
