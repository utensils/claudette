//! Where each row of the diff table sits. A hunk banner is taller than a line.
use super::{Arc, Row, diff_model};
use std::ops::Range;

pub const LH: f32 = 20.0;
/// `.hunkHeader`: 4pt padding and a 1pt rule above and below.
pub const HUNK_H: f32 = 28.0;

#[derive(Debug, Clone)]
pub struct Layout {
    len: usize,
    /// The banner rows, in order.
    pub hunks: Arc<[usize]>,
}

impl Layout {
    pub fn new(rows: &[Row]) -> Self {
        Self {
            len: rows.len(),
            hunks: diff_model::hunk_rows(rows).into(),
        }
    }

    pub fn top(&self, row: usize) -> f32 {
        let banners = self.hunks.partition_point(|&h| h < row);
        row as f32 * LH + banners as f32 * (HUNK_H - LH)
    }

    pub fn height(&self) -> f32 {
        self.top(self.len)
    }

    /// The row at `y`, or the last one below the end.
    pub fn row_at(&self, y: f32) -> usize {
        let (mut lo, mut hi) = (0, self.len);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.top(mid + 1) <= y {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo.min(self.len.saturating_sub(1))
    }

    pub fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        self.row_at(top)..(self.row_at(bottom) + 1).min(self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banners_push_the_rows_below_them_down() {
        let line = |l| Row::Line { h: 0, l };
        let rows = [Row::Hunk(0), line(0), line(1), Row::Hunk(1), line(0)];
        let at = Layout::new(&rows);
        let tops: Vec<_> = (0..=5).map(|i| at.top(i)).collect();
        assert_eq!(tops, [0., 28., 48., 68., 96., 116.]);
        assert_eq!(at.height(), 116.);
        for (y, row) in [(0., 0), (27.9, 0), (28., 1), (95., 3), (96., 4), (999., 4)] {
            assert_eq!(at.row_at(y), row, "{y}");
        }
        assert_eq!(at.visible(30., 70.), 1..4);
        assert_eq!(Layout::new(&[]).visible(0., 50.), 0..0);
    }
}
