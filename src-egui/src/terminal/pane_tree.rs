//! The recursive split-pane tree inside one terminal tab.
//!
//! Each leaf owns one PTY-backed pane; each split holds exactly two
//! children, a direction, and the fraction of the space the first child
//! gets. Closing a leaf promotes its sibling subtree into the parent's
//! place; closing the last leaf is refused (the caller closes the tab).
//!
//! Directions: `Horizontal` lays children out
//! side by side (a vertical divider, `Cmd+D`), `Vertical` stacks them
//! (a horizontal divider, `Cmd+Shift+D`).

use egui::{Pos2, Rect, pos2};

pub type PaneId = u64;

/// Smallest fraction either side of a divider can be dragged to.
pub const MIN_RATIO: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDirection {
    /// Children side by side; the divider is a vertical line.
    Horizontal,
    /// Children stacked; the divider is a horizontal line.
    Vertical,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PaneNode {
    Leaf {
        id: PaneId,
    },
    Split {
        /// Identifies the split for divider drags.
        id: PaneId,
        direction: SplitDirection,
        /// Fraction of the space the first child gets, in `MIN_RATIO..=1-MIN_RATIO`.
        ratio: f32,
        first: Box<PaneNode>,
        second: Box<PaneNode>,
    },
}

/// A divider between the two children of a split, in screen space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    pub split_id: PaneId,
    pub direction: SplitDirection,
    /// The full rect the split occupies (drag maths are relative to it).
    pub parent: Rect,
    /// The 1px line between the children.
    pub line: Rect,
}

impl PaneNode {
    pub fn leaf(id: PaneId) -> Self {
        Self::Leaf { id }
    }

    pub fn leaf_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_leaves(&mut out);
        out
    }

    fn collect_leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Self::Leaf { id } => out.push(*id),
            Self::Split { first, second, .. } => {
                first.collect_leaves(out);
                second.collect_leaves(out);
            }
        }
    }

    /// Give leaf `from` the id `to`.
    pub fn replace_leaf(&mut self, from: PaneId, to: PaneId) {
        match self {
            Self::Leaf { id } => {
                if *id == from {
                    *id = to;
                }
            }
            Self::Split { first, second, .. } => {
                first.replace_leaf(from, to);
                second.replace_leaf(from, to);
            }
        }
    }

    pub fn count_leaves(&self) -> usize {
        match self {
            Self::Leaf { .. } => 1,
            Self::Split { first, second, .. } => first.count_leaves() + second.count_leaves(),
        }
    }

    pub fn contains_leaf(&self, target: PaneId) -> bool {
        match self {
            Self::Leaf { id } => *id == target,
            Self::Split { first, second, .. } => {
                first.contains_leaf(target) || second.contains_leaf(target)
            }
        }
    }

    pub fn leftmost_leaf(&self) -> PaneId {
        match self {
            Self::Leaf { id } => *id,
            Self::Split { first, .. } => first.leftmost_leaf(),
        }
    }

    /// Replace leaf `target` with a split of `[target, new_leaf]`. The new
    /// pane goes second (right / below), like the React tree. Returns false
    /// when `target` is not a leaf of this tree.
    pub fn split(
        &mut self,
        target: PaneId,
        direction: SplitDirection,
        new_leaf: PaneId,
        split_id: PaneId,
    ) -> bool {
        match self {
            Self::Leaf { id } if *id == target => {
                *self = Self::Split {
                    id: split_id,
                    direction,
                    ratio: 0.5,
                    first: Box::new(Self::leaf(target)),
                    second: Box::new(Self::leaf(new_leaf)),
                };
                true
            }
            Self::Leaf { .. } => false,
            Self::Split { first, second, .. } => {
                first.split(target, direction, new_leaf, split_id)
                    || second.split(target, direction, new_leaf, split_id)
            }
        }
    }

    /// Remove leaf `target`, promoting its sibling subtree in place.
    /// Returns the leaf that should take focus (the leftmost leaf of the
    /// promoted sibling), or `None` when nothing was removed: the tree is a
    /// single leaf (close the tab instead) or `target` is not a leaf here.
    pub fn close(&mut self, target: PaneId) -> Option<PaneId> {
        let Self::Split { first, second, .. } = self else {
            return None;
        };
        let promote = |sibling: &PaneNode| (sibling.clone(), sibling.leftmost_leaf());
        let promoted = if matches!(**first, Self::Leaf { id } if id == target) {
            Some(promote(second))
        } else if matches!(**second, Self::Leaf { id } if id == target) {
            Some(promote(first))
        } else {
            None
        };
        if let Some((node, focus)) = promoted {
            *self = node;
            return Some(focus);
        }
        first.close(target).or_else(|| second.close(target))
    }

    /// Set the ratio of split `split_id` (clamped). Returns false when no
    /// split has that id.
    pub fn set_ratio(&mut self, split_id: PaneId, value: f32) -> bool {
        match self {
            Self::Leaf { .. } => false,
            Self::Split {
                id,
                ratio,
                first,
                second,
                ..
            } => {
                if *id == split_id {
                    *ratio = clamp_ratio(value);
                    true
                } else {
                    first.set_ratio(split_id, value) || second.set_ratio(split_id, value)
                }
            }
        }
    }

    #[cfg(test)]
    pub fn ratio(&self, split_id: PaneId) -> Option<f32> {
        match self {
            Self::Leaf { .. } => None,
            Self::Split {
                id,
                ratio,
                first,
                second,
                ..
            } => {
                if *id == split_id {
                    Some(*ratio)
                } else {
                    first.ratio(split_id).or_else(|| second.ratio(split_id))
                }
            }
        }
    }

    /// Lay the tree out in `rect`: one rect per leaf plus one divider per
    /// split. Each divider takes `gap` points between its children.
    pub fn layout(&self, rect: Rect, gap: f32) -> (Vec<(PaneId, Rect)>, Vec<Divider>) {
        let mut leaves = Vec::new();
        let mut dividers = Vec::new();
        self.layout_into(rect, gap, &mut leaves, &mut dividers);
        (leaves, dividers)
    }

    fn layout_into(
        &self,
        rect: Rect,
        gap: f32,
        leaves: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
    ) {
        match self {
            Self::Leaf { id } => leaves.push((*id, rect)),
            Self::Split {
                id,
                direction,
                ratio,
                first,
                second,
            } => {
                let (a, line, b) = split_rect(rect, *direction, *ratio, gap);
                dividers.push(Divider {
                    split_id: *id,
                    direction: *direction,
                    parent: rect,
                    line,
                });
                first.layout_into(a, gap, leaves, dividers);
                second.layout_into(b, gap, leaves, dividers);
            }
        }
    }

    /// The leaf nearest `from` in a direction, using the laid-out rects
    /// (a geometric take on the React `neighborLeaf`).
    pub fn neighbor(leaves: &[(PaneId, Rect)], from: PaneId, dx: f32, dy: f32) -> Option<PaneId> {
        let (_, origin) = leaves.iter().find(|(id, _)| *id == from)?;
        let c = origin.center();
        leaves
            .iter()
            .filter(|(id, r)| {
                *id != from && {
                    let d = r.center() - c;
                    d.x * dx + d.y * dy > 1.0
                }
            })
            .min_by(|(_, a), (_, b)| {
                let da = (a.center() - c).length();
                let db = (b.center() - c).length();
                da.total_cmp(&db)
            })
            .map(|(id, _)| *id)
    }
}

pub fn clamp_ratio(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(MIN_RATIO, 1.0 - MIN_RATIO)
    } else {
        0.5
    }
}

/// Split `rect` into `(first, divider_line, second)`.
pub fn split_rect(
    rect: Rect,
    direction: SplitDirection,
    ratio: f32,
    gap: f32,
) -> (Rect, Rect, Rect) {
    let ratio = clamp_ratio(ratio);
    match direction {
        SplitDirection::Horizontal => {
            let avail = (rect.width() - gap).max(0.0);
            let x = (rect.left() + avail * ratio).round();
            (
                Rect::from_min_max(rect.min, pos2(x, rect.bottom())),
                Rect::from_min_max(pos2(x, rect.top()), pos2(x + gap, rect.bottom())),
                Rect::from_min_max(pos2(x + gap, rect.top()), rect.max),
            )
        }
        SplitDirection::Vertical => {
            let avail = (rect.height() - gap).max(0.0);
            let y = (rect.top() + avail * ratio).round();
            (
                Rect::from_min_max(rect.min, pos2(rect.right(), y)),
                Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), y + gap)),
                Rect::from_min_max(pos2(rect.left(), y + gap), rect.max),
            )
        }
    }
}

/// The ratio a divider drag to `pointer` implies for its split.
pub fn ratio_for_pointer(divider: &Divider, pointer: Pos2) -> f32 {
    let p = divider.parent;
    let r = match divider.direction {
        SplitDirection::Horizontal => (pointer.x - p.left()) / p.width().max(1.0),
        SplitDirection::Vertical => (pointer.y - p.top()) / p.height().max(1.0),
    };
    clamp_ratio(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_panes() -> PaneNode {
        // [1 | [2 / 3]]
        let mut t = PaneNode::leaf(1);
        assert!(t.split(1, SplitDirection::Horizontal, 2, 100));
        assert!(t.split(2, SplitDirection::Vertical, 3, 101));
        t
    }

    #[test]
    fn split_puts_new_leaf_second() {
        let t = three_panes();
        assert_eq!(t.leaf_ids(), vec![1, 2, 3]);
        assert_eq!(t.count_leaves(), 3);
        assert!(t.contains_leaf(3));
        let mut t2 = t.clone();
        assert!(
            !t2.split(99, SplitDirection::Horizontal, 4, 102),
            "unknown leaf"
        );
        assert_eq!(t2, t);
    }

    #[test]
    fn close_promotes_sibling_and_focuses_its_leftmost_leaf() {
        let mut t = three_panes();
        // Closing 1 promotes the whole [2 / 3] subtree.
        assert_eq!(t.close(1), Some(2));
        assert_eq!(t.leaf_ids(), vec![2, 3]);
        assert!(matches!(
            t,
            PaneNode::Split {
                direction: SplitDirection::Vertical,
                ..
            }
        ));
        assert_eq!(t.close(3), Some(2));
        assert_eq!(t, PaneNode::leaf(2));
        assert_eq!(t.close(2), None, "the last leaf closes the tab instead");
    }

    #[test]
    fn close_nested_leaf_and_unknown_ids() {
        let mut t = three_panes();
        assert_eq!(t.close(42), None);
        assert_eq!(t.close(100), None, "split ids are never closed as leaves");
        assert_eq!(t.close(2), Some(3));
        assert_eq!(t.leaf_ids(), vec![1, 3]);
    }

    #[test]
    fn ratio_is_clamped_and_addressed_by_split_id() {
        let mut t = three_panes();
        assert_eq!(t.ratio(100), Some(0.5));
        assert!(t.set_ratio(101, 0.75));
        assert_eq!(t.ratio(101), Some(0.75));
        assert!(t.set_ratio(100, 5.0));
        assert_eq!(t.ratio(100), Some(1.0 - MIN_RATIO));
        assert!(t.set_ratio(100, f32::NAN));
        assert_eq!(t.ratio(100), Some(0.5));
        assert!(!t.set_ratio(7, 0.3));
    }

    #[test]
    fn layout_tiles_the_rect_without_overlap() {
        let mut t = three_panes();
        t.set_ratio(100, 0.25);
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(401.0, 201.0));
        let (leaves, dividers) = t.layout(rect, 1.0);
        assert_eq!(leaves.len(), 3);
        assert_eq!(dividers.len(), 2);
        let r1 = leaves[0].1;
        let r2 = leaves[1].1;
        let r3 = leaves[2].1;
        assert_eq!(r1.left(), 0.0);
        assert_eq!(r1.right(), 100.0);
        assert_eq!(r2.left(), 101.0);
        assert_eq!(r2.right(), 401.0);
        assert_eq!(r2.bottom() + 1.0, r3.top());
        let area: f32 = leaves.iter().map(|(_, r)| r.area()).sum::<f32>()
            + dividers.iter().map(|d| d.line.area()).sum::<f32>();
        assert!((area - rect.area()).abs() < 0.01);
    }

    #[test]
    fn divider_drag_maps_pointer_to_ratio() {
        let t = three_panes();
        let rect = Rect::from_min_size(pos2(10.0, 0.0), egui::vec2(200.0, 100.0));
        let (leaves, dividers) = t.layout(rect, 1.0);
        let d = dividers[0];
        assert_eq!(ratio_for_pointer(&d, pos2(60.0, 50.0)), 0.25);
        assert_eq!(ratio_for_pointer(&d, pos2(-500.0, 50.0)), MIN_RATIO);
        // Neighbours: right of 1 is one of the stacked panes; below 2 is 3.
        assert!(matches!(
            PaneNode::neighbor(&leaves, 1, 1.0, 0.0),
            Some(2 | 3)
        ));
        assert_eq!(PaneNode::neighbor(&leaves, 2, 0.0, 1.0), Some(3));
        assert_eq!(PaneNode::neighbor(&leaves, 2, 1.0, 0.0), None);
    }
}
