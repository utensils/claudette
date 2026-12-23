//! Layout cache and visible-range math for the virtualized transcript.
//!
//! The transcript is a column of rows (an optional "load earlier" header,
//! one row per message with its anchored tool chips, and a tail holding the
//! live turn / empty state / error). Each row's height is measured once per
//! wrap width and cached by a key derived from its content, so a frame only
//! lays out and paints the rows that intersect the viewport and positions
//! them from prefix sums of the cached heights.
//!
//! Heights measured at an older width or zoom stay as estimates (`stale`)
//! until they are re-measured, a few per frame, so dragging a sidebar does
//! not re-lay out the whole transcript every frame.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use egui::emath::GuiRounding as _;

use crate::ui::markdown::Block;

/// Vertical gap between rows (the transcript's `item_spacing.y`).
pub const GAP: f32 = 2.0;
/// Height changes up to this much (points) are rounding noise; see
/// [`Layout::record`].
pub const JITTER: f32 = 1.0;
/// Height assumed for a row that has never been measured.
pub const ESTIMATE: f32 = 64.0;
/// Sessions whose layout stays cached (most recently shown first). Older
/// ones are dropped so long transcripts do not stay resident.
pub const MAX_SESSIONS: usize = 4;

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// First captured CLI command, always above older pages.
    Invocation,
    /// "Load earlier messages" / "Loading messages".
    Header,
    Setup,
    /// Ephemeral slash reply. Never a rollback or pagination anchor.
    Local(usize),
    /// `messages[msg]` and the calls next to it; `turns[tools]` ends there.
    Message {
        msg: usize,
        tools: Option<usize>,
        around: super::calls::Around,
    },
    /// Live turn, empty state, error banner (always re-measured when shown).
    Tail,
    /// The cards a turn waits on, after everything else.
    Prompts,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub key: u64,
    pub kind: RowKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Measured {
    height: f32,
    /// The `Layout::generation` it was measured at.
    generation: u32,
}

/// Where the viewport was last frame, to keep it anchored when rows above
/// it change height or older messages are prepended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub key: u64,
    /// Viewport top minus the row's top (content points).
    pub delta: f32,
}

/// One session's cached layout.
#[derive(Default)]
pub struct Layout {
    pub(super) find: super::find::Index,
    /// Signature of the transcript the rows were built from.
    pub shape: Option<u64>,
    pub rows: Vec<Row>,
    /// The running task count after each saved turn.
    pub progress: Arc<[Option<crate::chat_state::tasks::Progress>]>,
    /// `tops[i]` = top of row `i` relative to the first row; `tops[n]` =
    /// total height of all rows including gaps.
    pub tops: Vec<f32>,
    heights: HashMap<u64, Measured>,
    /// Heights guessed for rows never measured.
    guesses: HashMap<u64, f32>,
    /// Bumped whenever the wrap width, zoom or language changes.
    pub generation: u32,
    measure_key: Option<(i32, i32, &'static str)>,
    /// Parsed markdown per message row key.
    pub blocks: HashMap<u64, Arc<Vec<Block>>>,
    pub anchor: Option<Anchor>,
    /// The viewport was at the end last frame (stick-to-bottom owns it).
    pub at_bottom: bool,
    /// Where the view was scrolled to last frame.
    pub offset: f32,
    /// It was pulled past an edge, which egui lets go of at its own pace.
    pub stretched: bool,
    /// A jump to the end landed: what is left of an earlier turn of the wheel
    /// is not to move it away again.
    pub landed: bool,
    /// The width or zoom changed in this frame.
    pub resizing: bool,
    /// The largest offset, as of the last frame.
    pub end: f32,
    /// Row-relative viewport top last frame.
    pub last_top: Option<f32>,
    /// The first message id when "load older" was requested (no refetch
    /// until the page arrives).
    pub older_requested: Option<String>,
}

/// A view that is off by more than this is put right.
const SHOWS: f32 = 0.5;

impl Layout {
    /// Keep the estimate until the regular, budgeted stale-row pass
    /// reaches this previously expanded row.
    pub(super) fn invalidate_height(&mut self, key: u64) {
        if let Some(m) = self.heights.get_mut(&key) {
            m.generation = self.generation.wrapping_sub(1);
        }
    }
    /// Set the wrap width and zoom, and note the language, whose captions wrap
    /// differently; returns true if cached heights became
    /// estimates.
    pub fn set_measure(&mut self, width: f32, pixels_per_point: f32) -> bool {
        let key = (
            (width * 2.0).round() as i32,
            (pixels_per_point * 100.0).round() as i32,
            crate::i18n::language(),
        );
        if self.measure_key == Some(key) {
            return false;
        }
        let had = self.measure_key.is_some();
        self.measure_key = Some(key);
        self.generation = self.generation.wrapping_add(1);
        had
    }

    /// Cached height of `key` and whether it is current (`fresh`).
    pub fn height(&self, key: u64) -> Option<(f32, bool)> {
        self.heights
            .get(&key)
            .map(|m| (m.height, m.generation == self.generation))
    }

    #[cfg(test)]
    pub fn is_fresh(&self, key: u64) -> bool {
        self.height(key).is_some_and(|(_, fresh)| fresh)
    }

    /// Record a measured height; true if the cached value changed.
    ///
    /// A current height within `JITTER` of the new one is kept: a row's
    /// pixel-rounded height can differ by a fraction of a point with its
    /// sub-pixel position, and at the bottom of a stick-to-bottom view its
    /// position depends on the total height, so accepting those changes
    /// would flip the total (and repaint) every frame.
    pub fn record(&mut self, key: u64, height: f32) -> bool {
        // egui's grid: sums of these are exact, so a row at the end of a long
        // chat stays on its pixel while rows above it are measured.
        let height = height.round_ui();
        let generation = self.generation;
        if let Some(old) = self.heights.get(&key)
            && old.generation == generation
            && (old.height - height).abs() <= JITTER
        {
            return false;
        }
        self.heights.insert(key, Measured { height, generation });
        self.guesses.remove(&key);
        true
    }

    /// Count `key` with this height until it is measured.
    pub fn guess(&mut self, key: u64, height: f32) {
        self.guesses.insert(key, height);
    }

    /// The height of `key`, or the best guess at it.
    pub fn row_height(&self, key: u64) -> f32 {
        let guess = || self.guesses.get(&key).copied().unwrap_or(ESTIMATE);
        self.height(key).map_or_else(guess, |(h, _)| h)
    }

    /// The view is at the end of the chat, or opens there.
    pub fn at_end(&self) -> bool {
        self.at_bottom || (self.last_top.is_none() && self.anchored_top().is_none())
    }

    /// Replace the rows (when the transcript changed shape), dropping
    /// heights and parsed markdown for rows that are gone.
    pub fn set_rows(&mut self, shape: u64, rows: Vec<Row>) {
        self.shape = Some(shape);
        self.rows = rows;
        let live: std::collections::HashSet<u64> = self.rows.iter().map(|r| r.key).collect();
        self.heights.retain(|k, _| live.contains(k));
        self.guesses.retain(|k, _| live.contains(k));
        self.find.retain(&live);
        self.blocks.retain(|k, _| live.contains(k));
        self.rebuild_tops();
    }

    /// The gap under row `i`: none above an empty tail, or at the end.
    pub fn gap(&self, i: usize) -> f32 {
        let empty = |r: &Row| r.kind == RowKind::Tail && self.row_height(r.key) == 0.;
        match self.rows.get(i + 1) {
            Some(next) if !empty(next) => GAP,
            _ => 0.,
        }
    }

    /// Recompute `tops` from the cached heights (estimates included).
    pub fn rebuild_tops(&mut self) {
        let mut tops = Vec::with_capacity(self.rows.len() + 1);
        let mut y = 0.0;
        for (i, row) in self.rows.iter().enumerate() {
            tops.push(y);
            y += self.row_height(row.key) + self.gap(i);
        }
        tops.push(y);
        self.tops = tops;
    }

    pub fn total(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    /// Rows that intersect `[top, bottom)` (row-relative coordinates).
    pub fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        visible_range(&self.tops, top, bottom)
    }

    /// Index of the row with `key`.
    pub fn index_of(&self, key: u64) -> Option<usize> {
        self.rows.iter().position(|r| r.key == key)
    }

    /// Where the viewport top should be (row-relative) to keep the anchor
    /// row in the same place.
    pub fn anchored_top(&self) -> Option<f32> {
        let a = self.anchor?;
        let i = self.index_of(a.key)?;
        Some(self.tops[i] + a.delta)
    }

    /// Where to put a view that rows above it moved, if that shows. What does
    /// not show yet stays in the anchor (`reanchor`) and counts next time.
    pub fn moved_to(&self) -> Option<f32> {
        let after = self.anchored_top().filter(|_| !self.at_bottom)?;
        self.last_top
            .is_none_or(|before| (after - before).abs() > SHOWS)
            .then_some(after)
    }

    /// The anchor for a view now at `top`, which was to be at `kept`: the one
    /// it has if it did not move. Far down a long chat an offset is good to a
    /// sixteenth of a point, and rows measured above over many frames would
    /// add that up, as they would shifts too small to follow.
    pub fn reanchor(&self, top: f32, kept: Option<f32>) -> Option<Anchor> {
        let still = kept.is_some_and(|kept| (top - kept).abs() < 0.07);
        if still
            && !self.at_bottom
            && self
                .anchored_top()
                .is_some_and(|after| (after - top).abs() <= SHOWS)
        {
            return self.anchor;
        }
        let new = self.anchor_at(top);
        match (self.anchor, new) {
            (Some(old), Some(new)) if old.key == new.key && (old.delta - new.delta).abs() < 0.1 => {
                Some(old)
            }
            _ => new,
        }
    }

    /// The row at the viewport top, as an anchor.
    pub fn anchor_at(&self, top: f32) -> Option<Anchor> {
        let r = self.visible(top, top + 1.0);
        let i = r.start;
        let row = self.rows.get(i)?;
        Some(Anchor {
            key: row.key,
            delta: top - self.tops[i],
        })
    }

    /// Rows without a current height: `(index, stale)`, where `stale`
    /// means an estimate from an older width or zoom exists.
    pub fn unmeasured(&self) -> impl Iterator<Item = (usize, bool)> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| match self.height(r.key) {
                None => Some((i, false)),
                Some((_, false)) => Some((i, true)),
                Some((_, true)) => None,
            })
    }
}

/// Rows `i` with `tops[i] < bottom` and `tops[i + 1] > top`. `tops` has one
/// more entry than there are rows.
pub fn visible_range(tops: &[f32], top: f32, bottom: f32) -> Range<usize> {
    let n = tops.len().saturating_sub(1);
    if n == 0 || bottom <= top {
        return 0..0;
    }
    let first = tops[1..].partition_point(|&end| end <= top);
    let last = tops[..n].partition_point(|&start| start < bottom);
    first.min(last)..last
}

/// Per-session layouts, most recently used first; at most `MAX_SESSIONS`.
#[derive(Default)]
pub struct Caches {
    order: VecDeque<String>,
    map: HashMap<String, Layout>,
    /// Where a dropped layout was scrolled to, if not at the end.
    parked: HashMap<String, Anchor>,
}

impl Caches {
    /// The layout for `session`, marking it most recently used and dropping
    /// the least recently used beyond `MAX_SESSIONS`.
    pub fn touch(&mut self, session: &str) -> &mut Layout {
        if self.order.front().map(String::as_str) != Some(session) {
            self.order.retain(|s| s != session);
            self.order.push_front(session.to_string());
            while self.order.len() > MAX_SESSIONS {
                if let Some(old) = self.order.pop_back()
                    && let Some(lay) = self.map.remove(&old)
                    && let Some(anchor) = lay.anchor.filter(|_| !lay.at_bottom)
                {
                    self.parked.insert(old, anchor);
                }
            }
        }
        let parked = &mut self.parked;
        self.map
            .entry(session.to_string())
            .or_insert_with(|| Layout {
                anchor: parked.remove(session),
                ..Layout::default()
            })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    pub fn contains(&self, session: &str) -> bool {
        self.map.contains_key(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize) -> Vec<Row> {
        (0..n)
            .map(|i| Row {
                key: i as u64 + 1,
                kind: RowKind::Message {
                    msg: i,
                    tools: None,
                    around: Default::default(),
                },
            })
            .collect()
    }

    #[test]
    fn a_chat_dropped_from_the_cache_comes_back_where_it_was() {
        let mut c = Caches::default();
        let at = Anchor { key: 7, delta: 3. };
        c.touch("up").anchor = Some(at);
        let end = c.touch("end");
        end.anchor = Some(at);
        end.at_bottom = true;
        for i in 0..MAX_SESSIONS {
            c.touch(&i.to_string());
        }
        assert_eq!(c.touch("up").anchor, Some(at));
        assert_eq!(c.touch("end").anchor, None, "opens at the end");
    }

    fn layout(heights: &[f32]) -> Layout {
        let mut l = Layout::default();
        l.set_measure(600.0, 2.0);
        l.set_rows(1, rows(heights.len()));
        for (i, h) in heights.iter().enumerate() {
            l.record(i as u64 + 1, *h);
        }
        l.rebuild_tops();
        l
    }

    #[test]
    fn prefix_sums_include_gaps() {
        let l = layout(&[10.0, 20.0, 30.0]);
        assert_eq!(l.tops, vec![0.0, 12.0, 34.0, 64.0]);
        assert_eq!(l.total(), 64.0);
    }

    #[test]
    fn visible_range_intersects_the_viewport() {
        let l = layout(&[10.0, 20.0, 30.0, 40.0]);
        // tops: 0, 12, 34, 66, 106
        assert_eq!(l.visible(0.0, 5.0), 0..1);
        assert_eq!(l.visible(11.0, 13.0), 0..2);
        assert_eq!(l.visible(12.0, 34.0), 1..2);
        assert_eq!(l.visible(40.0, 1000.0), 2..4);
        assert_eq!(l.visible(200.0, 300.0), 4..4);
        assert_eq!(l.visible(-50.0, -1.0), 0..0);
        assert_eq!(visible_range(&[0.0], 0.0, 10.0), 0..0);
    }

    #[test]
    fn unknown_rows_use_the_estimate() {
        let mut l = Layout::default();
        l.set_measure(600.0, 2.0);
        l.set_rows(1, rows(3));
        assert_eq!(l.total(), 3.0 * ESTIMATE + 2.0 * GAP);
        assert_eq!(l.unmeasured().count(), 3);
        assert!(l.record(2, 10.0));
        assert!(!l.record(2, 10.6), "sub-pixel jitter is not a change");
        assert!(!l.record(2, 10.0 - JITTER));
        assert_eq!(l.height(2), Some((10.0, true)), "the first value is kept");
        assert!(l.record(2, 12.0));
        assert_eq!(
            l.unmeasured().collect::<Vec<_>>(),
            vec![(0, false), (2, false)]
        );
    }

    #[test]
    fn width_change_makes_heights_stale_estimates() {
        let mut l = layout(&[10.0, 20.0]);
        assert!(!l.set_measure(600.0, 2.0), "same width keeps heights fresh");
        assert!(l.is_fresh(1));
        assert!(l.set_measure(500.0, 2.0));
        assert_eq!(l.height(1), Some((10.0, false)));
        assert_eq!(
            l.unmeasured().collect::<Vec<_>>(),
            vec![(0, true), (1, true)]
        );
        // Zoom (pixels per point) counts as a new measure too.
        l.record(1, 12.0);
        assert!(l.set_measure(500.0, 2.5));
        assert!(!l.is_fresh(1));
    }

    #[test]
    fn a_language_switch_makes_heights_stale_estimates() {
        crate::i18n::set_language("en");
        let mut l = layout(&[10.0, 20.0]);
        assert!(!l.set_measure(600.0, 2.0));
        crate::i18n::set_language("fr");
        assert!(l.set_measure(600.0, 2.0));
        assert_eq!(l.height(1), Some((10.0, false)));
        assert!(!l.set_measure(600.0, 2.0), "once per switch");
        crate::i18n::set_language("en");
    }

    #[test]
    fn anchor_survives_a_prepend() {
        let mut l = layout(&[10.0, 20.0, 30.0]);
        l.anchor = l.anchor_at(20.0);
        assert_eq!(l.anchor, Some(Anchor { key: 2, delta: 8.0 }));
        // Two older rows (keys 10, 11) arrive above.
        let mut new_rows = vec![
            Row {
                key: 10,
                kind: RowKind::Header,
            },
            Row {
                key: 11,
                kind: RowKind::Header,
            },
        ];
        new_rows.extend(rows(3));
        l.set_rows(2, new_rows);
        l.record(10, 100.0);
        l.record(11, 50.0);
        l.rebuild_tops();
        // Row 2 now starts at 100 + 2 + 50 + 2 + 10 + 2 = 166.
        assert_eq!(l.anchored_top(), Some(166.0 + 8.0));
    }

    #[test]
    fn small_shifts_above_the_view_add_up_to_one_that_is_followed() {
        let mut l = layout(&[40.0; 40]);
        l.last_top = Some(1000.0);
        l.anchor = l.anchor_at(1000.0);
        let anchor = l.anchor;
        let mut followed = 0;
        for key in 1..=20 {
            // Told apart from jitter: measured for the first time.
            l.heights.remove(&key);
            l.record(key, 40.3);
            l.rebuild_tops();
            let kept = l.moved_to().or(l.last_top);
            followed += usize::from(l.moved_to().is_some());
            let top = kept.unwrap();
            l.last_top = kept;
            l.anchor = l.reanchor(top, kept);
            assert_eq!(l.anchor, anchor);
            let off = l.anchored_top().unwrap() - top;
            assert!(off.abs() <= SHOWS, "off by {off} after {key} rows");
        }
        assert!((5..=10).contains(&followed), "{followed}");
        // A move of the user's own is a new place.
        let top = l.last_top.unwrap();
        l.anchor = l.reanchor(top + 0.2, l.last_top);
        assert_ne!(l.anchor, anchor);
    }

    #[test]
    fn set_rows_drops_gone_rows() {
        let mut l = layout(&[10.0, 20.0, 30.0]);
        l.blocks.insert(3, Arc::new(Vec::new()));
        l.set_rows(9, rows(2));
        assert!(l.height(3).is_none());
        assert!(l.blocks.is_empty());
        assert_eq!(l.height(1), Some((10.0, true)));
    }

    #[test]
    fn caches_keep_the_most_recent_sessions() {
        let mut c = Caches::default();
        for i in 0..MAX_SESSIONS + 2 {
            c.touch(&format!("s{i}"));
        }
        assert_eq!(c.len(), MAX_SESSIONS);
        assert!(!c.contains("s0") && !c.contains("s1"));
        // Touching an old one moves it to the front.
        c.touch("s2");
        c.touch("new");
        assert!(c.contains("s2"));
        assert!(!c.contains("s3"));
    }
}
