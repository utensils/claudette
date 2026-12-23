//! Cards in a row are as tall as the tallest one, as a CSS grid stretches
//! them. The heights are the ones the last frame measured, so nothing is laid
//! out twice; a change shows a frame later.

use egui::{Id, Ui};

/// The cards of one grid, in the order they are drawn.
pub struct TileHeights {
    id: Id,
    per_row: usize,
    /// Content heights before any stretching, last frame and this one.
    last: Vec<f32>,
    now: Vec<f32>,
}

impl TileHeights {
    pub fn load(ui: &Ui, id: Id, per_row: usize) -> Self {
        Self {
            id,
            per_row: per_row.max(1),
            last: ui.data(|d| d.get_temp(id)).unwrap_or_default(),
            now: Vec::new(),
        }
    }

    /// After a card's content: note its own height, then stretch the card to
    /// the tallest of its row.
    pub fn stretch(&mut self, ui: &mut Ui) {
        let row = self.now.len() / self.per_row;
        self.now.push(ui.min_rect().height());
        if let Some(cards) = self.last.chunks(self.per_row).nth(row) {
            let tallest = cards.iter().copied().fold(0.0, f32::max);
            ui.expand_to_include_y(ui.min_rect().top() + tallest);
        }
    }

    pub fn store(self, ui: &Ui) {
        if self.now != self.last {
            ui.ctx().request_repaint();
            ui.data_mut(|d| d.insert_temp(self.id, self.now));
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{Rect, Sense, pos2, vec2};

    use super::*;

    /// The outer heights of cards with these content heights, and whether
    /// the frame asked for another.
    fn frame(ctx: &egui::Context, per_row: usize, content: &[f32]) -> (Vec<f32>, bool) {
        let mut out = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 900.0))),
            ..Default::default()
        };
        let mut full = ctx.run_ui(input, |ui| {
            let mut heights = TileHeights::load(ui, Id::unique("tiles"), per_row);
            for h in content {
                let card = ui.vertical(|ui| {
                    ui.allocate_exact_size(vec2(50.0, *h), Sense::hover());
                    heights.stretch(ui);
                });
                out.push(card.response.rect.height());
            }
            heights.store(ui);
        });
        full.textures_delta.clear();
        let again = full
            .viewport_output
            .values()
            .any(|v| v.repaint_delay == std::time::Duration::ZERO);
        (out, again)
    }

    #[test]
    fn every_card_in_a_row_takes_the_tallest_ones_height() {
        let ctx = egui::Context::default();
        frame(&ctx, 4, &[]);
        let (first, again) = frame(&ctx, 4, &[60.0, 90.0, 110.0, 70.0]);
        assert_eq!(first, [60.0, 90.0, 110.0, 70.0]);
        assert!(again, "a new height is drawn with the next frame");
        assert_eq!(frame(&ctx, 4, &[60.0, 90.0, 110.0, 70.0]).0, [110.0; 4]);
        // At rest nothing asks for more frames.
        for _ in 0..3 {
            frame(&ctx, 4, &[60.0, 90.0, 110.0, 70.0]);
        }
        assert!(!frame(&ctx, 4, &[60.0, 90.0, 110.0, 70.0]).1);

        // The row shrinks with its tallest card.
        frame(&ctx, 4, &[60.0, 90.0, 50.0, 70.0]);
        assert_eq!(frame(&ctx, 4, &[60.0, 90.0, 50.0, 70.0]).0, [90.0; 4]);

        // Two rows of two each take their own.
        frame(&ctx, 2, &[60.0, 90.0, 50.0, 70.0]);
        let two = frame(&ctx, 2, &[60.0, 90.0, 50.0, 70.0]).0;
        assert_eq!(two, [90.0, 90.0, 70.0, 70.0]);
    }
}
