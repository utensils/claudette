//! Claudette: remembers shape plans, and how short runs of text were shaped.
//!
//! Shaping is most of what laying out new text costs, and three quarters of
//! that is working out which of a font's features apply to a script. Code then
//! repeats the same few words. The outcome is in font units, so it holds for
//! any size.

use alloc::sync::Arc;

use super::{face_store::FontFaceKey, font_face::FontFace};

/// One glyph as the shaper placed it, in font units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shaped {
    pub glyph_id: u32,
    /// Where its characters start in the run, in bytes.
    pub cluster: u32,
    pub x_advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
}

type Run = Arc<[Shaped]>;

/// Longer runs (in bytes) rarely come back once they have scrolled away.
const MAX_LEN: usize = 48;

/// Runs to collect before the ones not used since are dropped.
const GENERATION: usize = 4096;

/// The runs of a face, by their buffer flags.
type Runs = ahash::HashMap<(FontFaceKey, u32), ahash::HashMap<Box<str>, Run>>;

/// More faces and scripts than are ever on screen together.
const MAX_PLANS: usize = 64;

/// Which features of a face apply to a script.
#[derive(Default)]
pub(super) struct Plans(Vec<(FontFaceKey, harfrust::ShapePlan)>);

impl Plans {
    /// The plan for the text in `buffer`, whose properties are set.
    pub fn get(
        &mut self,
        key: FontFaceKey,
        font: &harfrust::Font,
        buffer: &harfrust::Buffer,
    ) -> &harfrust::ShapePlan {
        let (direction, script) = (buffer.direction(), buffer.script());
        let found = self.0.iter().position(|(face, plan)| {
            *face == key
                && plan.direction() == direction
                && plan.script() == script
                && plan.language() == buffer.language()
        });
        let at = found.unwrap_or_else(|| {
            if self.0.len() == MAX_PLANS {
                self.0.clear();
            }
            let plan = harfrust::ShapePlan::new(font, direction, script, buffer.language(), &[]);
            self.0.push((key, plan));
            self.0.len() - 1
        });
        &self.0[at].1
    }
}

#[derive(Default)]
pub(super) struct ShapeCache {
    pub runs: ShapedRuns,
    pub plans: Plans,
}

#[derive(Default)]
pub(super) struct ShapedRuns {
    recent: Runs,
    older: Runs,
    /// How many runs `recent` has.
    len: usize,
}

impl ShapedRuns {
    /// `shape` runs only for text not seen lately.
    pub fn get(
        &mut self,
        face: FontFaceKey,
        flags: harfrust::BufferFlags,
        text: &str,
        shape: impl FnOnce() -> Run,
    ) -> Run {
        if MAX_LEN < text.len() {
            return shape();
        }
        let key = (face, flags.bits());
        if let Some(run) = self.recent.get(&key).and_then(|runs| runs.get(text)) {
            return Arc::clone(run);
        }
        let run = match self.older.get_mut(&key).and_then(|runs| runs.remove(text)) {
            Some(run) => run,
            None => shape(),
        };
        if self.len == GENERATION {
            self.older = core::mem::take(&mut self.recent);
            self.len = 0;
        }
        self.recent
            .entry(key)
            .or_default()
            .insert(text.into(), Arc::clone(&run));
        self.len += 1;
        run
    }
}

impl FontFace {
    /// Whether shaping depends on nothing but the text.
    pub(super) fn shapes_alike(&self, coords: &super::VariationCoords) -> bool {
        coords.as_ref().is_empty() && self.tweak().coords.as_ref().is_empty()
    }
}
