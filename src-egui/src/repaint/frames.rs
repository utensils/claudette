//! The frames that are still on screen or in a buffer, as items.

use std::collections::VecDeque;

use egui::TextureId;
use egui::epaint::ClippedShape;

use super::item::{Builder, Item, Outline, Textures};
use super::plan::{self, Plan};
use super::rect::PxRect;

/// What a frame is painted with. When any of it changes, everything does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub size: [u32; 2],
    pub pixels_per_point: f32,
    pub clear_color: [f32; 4],
}

impl Look {
    pub fn screen(&self) -> PxRect {
        PxRect::new(0, 0, self.size[0] as i32, self.size[1] as i32)
    }
}

#[derive(Default)]
pub struct Frames {
    look: Option<Look>,
    newest: Vec<Item>,
    /// Frames shown before it, latest first.
    shown: VecDeque<Vec<Item>>,
    textures: Textures,
    outline: Option<Outline>,
    unique: u64,
}

impl Frames {
    /// The newest frame, back to front.
    pub fn items(&self) -> &[Item] {
        &self.newest
    }

    /// Takes a new frame.
    pub fn push(&mut self, look: Look, shapes: Vec<ClippedShape>) {
        if self.look.replace(look) != Some(look) {
            self.shown.clear();
            self.outline = None;
        }
        let mut items = Vec::with_capacity(self.newest.len() + 16);
        Builder {
            pixels_per_point: look.pixels_per_point,
            screen: look.screen(),
            textures: &self.textures,
            outline: self
                .outline
                .get_or_insert_with(|| Outline::new(look.pixels_per_point)),
            unique: &mut self.unique,
        }
        .build(shapes, &mut items);
        self.newest = items;
    }

    /// What sets the newest frame apart from the one shown `age` frames ago
    /// (1 is the one on screen, 0 unknown).
    pub fn since(&self, age: usize, moves: bool) -> Plan {
        let screen = self.look.map_or_else(PxRect::default, |l| l.screen());
        match age.checked_sub(1).and_then(|i| self.shown.get(i)) {
            Some(old) => plan::plan(old, &self.newest, screen, moves),
            None => Plan::everything(screen),
        }
    }

    /// Whether the newest frame looks like the one on screen, item by item.
    #[cfg(any(target_os = "macos", test))]
    pub fn unchanged(&self) -> bool {
        self.shown.front().is_some_and(|old| {
            old.len() == self.newest.len()
                && old
                    .iter()
                    .zip(&self.newest)
                    .all(|(a, b)| (a.key, a.anchor, a.clip) == (b.key, b.anchor, b.clip))
        })
    }

    /// The newest frame is on screen from here on. `keep`: how many older
    /// ones a buffer may still hold.
    pub fn show(&mut self, keep: usize) {
        self.shown.push_front(std::mem::take(&mut self.newest));
        self.shown.truncate(keep);
    }

    /// `whole`: all of it, not a part.
    pub fn texture_changed(&mut self, id: TextureId, whole: bool) {
        self.textures.changed(id, whole);
    }

    pub fn texture_freed(&mut self, id: TextureId) {
        self.textures.freed(id);
    }

    /// The next frame is painted from scratch.
    pub fn forget(&mut self) {
        self.look = None;
    }
}
