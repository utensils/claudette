//! Column correction for direct Kitty placements on otherwise empty rows.
//!
//! Ghostty reflows pins with the text. On an empty row a pin can end up
//! in the same column as another picture, even after growing the window.
//! Keep following the pin vertically while painting at the original column.

use super::RenderGrid;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Pin {
    // Replacing image pixels keeps existing placements. Use the image ID,
    // leaving the per-transmission generation to the texture cache.
    image: u32,
    placement: u32,
    column: i32,
}

#[derive(Default)]
pub(super) struct ImageColumns {
    generation: u64,
    // Placement iteration order is stable within one storage generation.
    fixed: HashMap<usize, (Pin, i32)>,
    previous: HashMap<Pin, i32>,
}

impl ImageColumns {
    pub(super) fn update(&mut self, generation: u64) {
        self.previous.clear();
        if generation == 0 {
            self.fixed.clear();
        } else if self.generation != generation {
            // An unrelated upload or deletion can reshuffle the iterator.
            // Reconcile surviving placements by identity and last observed
            // pin. An explicit move to another column wins.
            self.previous.extend(self.fixed.drain().map(|(_, v)| v));
        }
        self.generation = generation;
    }

    pub(super) fn column(
        &mut self,
        index: usize,
        grid: &RenderGrid,
        image: u32,
        placement: u32,
        y: i32,
        x: i32,
    ) -> i32 {
        if let Some((pin, saved)) = self.fixed.get_mut(&index) {
            pin.column = x;
            return *saved;
        }
        let pin = Pin {
            image,
            placement,
            column: x,
        };
        let column = match self.previous.remove(&pin) {
            Some(saved) => saved,
            None if grid
                .rows
                .get(y as usize)
                .is_some_and(|row| row.text.is_empty() && row.placeholders.is_empty()) =>
            {
                x
            }
            None => return x,
        };
        self.fixed.insert(index, (pin, column));
        column
    }
}
