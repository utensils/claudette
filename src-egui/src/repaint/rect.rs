//! Whole-pixel rectangles, and the short list of them that a frame redraws.

/// A rectangle in physical pixels, `x1` / `y1` exclusive, origin top left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PxRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PxRect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub const fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub const fn width(self) -> i32 {
        self.x1 - self.x0
    }

    pub const fn height(self) -> i32 {
        self.y1 - self.y0
    }

    pub const fn area(self) -> i64 {
        if self.is_empty() {
            0
        } else {
            self.width() as i64 * self.height() as i64
        }
    }

    pub fn intersect(self, o: Self) -> Self {
        Self::new(
            self.x0.max(o.x0),
            self.y0.max(o.y0),
            self.x1.min(o.x1),
            self.y1.min(o.y1),
        )
    }

    /// The smallest rectangle around both.
    pub fn union(self, o: Self) -> Self {
        Self::new(
            self.x0.min(o.x0),
            self.y0.min(o.y0),
            self.x1.max(o.x1),
            self.y1.max(o.y1),
        )
    }

    pub const fn contains(self, o: Self) -> bool {
        o.is_empty() || (self.x0 <= o.x0 && self.y0 <= o.y0 && self.x1 >= o.x1 && self.y1 >= o.y1)
    }

    /// Saturating, so an "infinite" rectangle stays one.
    pub const fn translate(self, [dx, dy]: [i32; 2]) -> Self {
        Self::new(
            self.x0.saturating_add(dx),
            self.y0.saturating_add(dy),
            self.x1.saturating_add(dx),
            self.y1.saturating_add(dy),
        )
    }

    /// What is left of `self` outside `o`: up to four pieces.
    pub fn minus(self, o: Self, mut out: impl FnMut(Self)) {
        let i = self.intersect(o);
        if i.is_empty() {
            if !self.is_empty() {
                out(self);
            }
            return;
        }
        for piece in [
            Self::new(self.x0, self.y0, self.x1, i.y0),
            Self::new(self.x0, i.y1, self.x1, self.y1),
            Self::new(self.x0, i.y0, i.x0, i.y1),
            Self::new(i.x1, i.y0, self.x1, i.y1),
        ] {
            if !piece.is_empty() {
                out(piece);
            }
        }
    }
}

/// The parts of the window a frame has to redraw. The rectangles may overlap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Damage {
    rects: Vec<PxRect>,
    /// More rectangles than this are merged, however far apart they are.
    most: usize,
    /// Pixels it is worth painting in vain to have one rectangle less.
    waste: i64,
}

impl Default for Damage {
    /// For painting on the CPU, where pixels are what costs.
    fn default() -> Self {
        Self {
            rects: Vec::new(),
            most: 16,
            waste: 3_000,
        }
    }
}

impl Damage {
    /// For a GPU: pixels are cheap, another round of draw calls is not.
    pub fn for_gpu() -> Self {
        Self {
            rects: Vec::new(),
            most: 6,
            waste: 40_000,
        }
    }

    pub fn rects(&self) -> &[PxRect] {
        &self.rects
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn clear(&mut self) {
        self.rects.clear();
    }

    /// Pixels covered, overlaps counted twice.
    pub fn area(&self) -> i64 {
        self.rects.iter().map(|r| r.area()).sum()
    }

    pub fn add(&mut self, mut r: PxRect) {
        if r.is_empty() || self.rects.iter().any(|o| o.contains(r)) {
            return;
        }
        // Joining one rectangle can make the next one worth joining too.
        while let Some((i, waste)) = self.cheapest(r) {
            let full = self.rects.len() >= self.most;
            if waste > self.waste && !full {
                break;
            }
            r = self.rects.swap_remove(i).union(r);
        }
        self.rects.push(r);
    }

    /// The rectangle that joins `r` for the fewest extra pixels.
    fn cheapest(&self, r: PxRect) -> Option<(usize, i64)> {
        self.rects
            .iter()
            .map(|o| o.union(r).area() - o.area() - r.area() + o.intersect(r).area())
            .enumerate()
            .min_by_key(|(_, waste)| *waste)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_join_and_distant_rects_stay_apart() {
        let mut d = Damage::default();
        for y in 0..40 {
            d.add(PxRect::new(10, y * 20, 700, y * 20 + 22));
        }
        assert_eq!(d.rects(), [PxRect::new(10, 0, 700, 802)]);
        d.add(PxRect::new(1000, 700, 1010, 710));
        assert_eq!(d.rects().len(), 2);
    }

    #[test]
    fn the_list_stays_short_and_covers_everything_added() {
        let added: Vec<_> = (0..200)
            .map(|i| {
                let (x, y) = (i * 7919 % 2000, i * 104_729 % 1500);
                PxRect::new(x, y, x + 9, y + 9)
            })
            .collect();
        for mut d in [Damage::default(), Damage::for_gpu()] {
            for r in &added {
                d.add(*r);
            }
            assert!(d.rects().len() <= d.most);
            for r in &added {
                assert!(d.rects().iter().any(|o| o.contains(*r)), "{r:?} lost");
            }
        }
    }

    #[test]
    fn cutting_a_hole_keeps_exactly_the_rest() {
        let (whole, hole) = (PxRect::new(0, 0, 10, 8), PxRect::new(3, 2, 7, 20));
        let mut left = Vec::new();
        whole.minus(hole, |r| left.push(r));
        let area: i64 = left.iter().map(|r| r.area()).sum();
        assert_eq!(area, whole.area() - whole.intersect(hole).area());
        assert!(left.iter().all(|r| r.intersect(hole).is_empty()));
        whole.minus(whole, |r| panic!("{r:?} is left"));
    }
}
