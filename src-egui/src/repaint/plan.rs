//! What a frame has to redraw, worked out from the shapes of the last one.
//!
//! Both frames are lists of items in paint order. Take the longest run of
//! items they share, in the same order: a pixel that no other item touches is
//! covered by the same items in the same order in both, so it already has its
//! colour. Everything else is damage.
//!
//! A scroll moves most items of one clip rectangle by the same whole number of
//! pixels. Then the pixels there are moved first, and the comparison is made
//! against the last frame moved the same way.

use std::collections::HashMap;

use super::item::{Hash, Item};
use super::rect::{Damage, PxRect};

/// Pixels to move before anything is drawn: `area` as it is afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift {
    pub area: PxRect,
    pub by: [i32; 2],
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub shifts: Vec<Shift>,
    pub damage: Damage,
}

impl Plan {
    pub fn everything(screen: PxRect) -> Self {
        let mut damage = Damage::default();
        damage.add(screen);
        Self {
            shifts: Vec::new(),
            damage,
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.shifts.is_empty() && self.damage.is_empty()
    }
}

/// Below this, looking for a scroll costs more than it can save.
const WORTH_SHIFTING: i64 = 40_000;

/// Panes that can scroll in one frame (both sides of a diff, say).
const MAX_SHIFTS: usize = 3;

/// `moves`: whether pixels can be moved for less than painting them, which goes
/// for painting on the CPU.
pub fn plan(old: &[Item], new: &[Item], screen: PxRect, moves: bool) -> Plan {
    let changes = compare(old, new, screen, [0, 0]);
    let mut plan = Plan::default();
    if !moves {
        plan.damage = Damage::for_gpu();
    }
    for r in &changes.areas {
        plan.damage.add(*r);
    }
    if !moves || plan.damage.area() < WORTH_SHIFTING {
        return plan;
    }
    // Areas settled by a shift, and what is left to draw inside them.
    let mut settled: Vec<PxRect> = Vec::new();
    let mut inside: Vec<PxRect> = Vec::new();
    for (area, by) in scrolls(&changes, old, new) {
        if settled.iter().any(|s| !s.intersect(area).is_empty()) {
            continue;
        }
        let kept = area.intersect(area.translate(by));
        let mut left = Damage::default();
        area.minus(kept, |r| left.add(r));
        for r in compare(old, new, kept, by).areas {
            left.add(r);
        }
        if left.area() * 10 > area.area() * 8 {
            continue;
        }
        inside.extend_from_slice(left.rects());
        settled.push(area);
        plan.shifts.push(Shift { area: kept, by });
        if settled.len() == MAX_SHIFTS {
            break;
        }
    }
    if settled.is_empty() {
        return plan;
    }
    let mut outside = changes.areas;
    for area in settled {
        let mut left = Vec::with_capacity(outside.len());
        for r in outside {
            r.minus(area, |piece| left.push(piece));
        }
        outside = left;
    }
    plan.damage.clear();
    for r in outside.into_iter().chain(inside) {
        plan.damage.add(r);
    }
    plan
}

/// What sets two frames apart inside one area.
#[derive(Default)]
struct Changes {
    /// Items of each frame that the other does not have.
    old: Vec<u32>,
    new: Vec<u32>,
    /// Where those items show.
    areas: Vec<PxRect>,
}

/// An item as seen through `area`.
struct Seen {
    key: u64,
    item: u32,
    shows: PxRect,
}

/// The items that show in `area` once moved `by` pixels.
fn seen(items: &[Item], area: PxRect, by: [i32; 2]) -> Vec<Seen> {
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let clip = item.clip.translate(by).intersect(area);
        let shows = item.bounds.translate(by).intersect(clip);
        if shows.is_empty() {
            continue;
        }
        let mut h = Hash::default();
        if clip.contains(area) && item.flat.translate(by).contains(area) {
            // One colour throughout, wherever its edges are.
            h.word(1);
            h.word(u64::from(u32::from_le_bytes(item.fill.to_array())));
        } else {
            h.word(item.key);
            h.point([item.anchor[0] + by[0], item.anchor[1] + by[1]]);
            // Clipping counts only where it cuts something off in here.
            if !clip.contains(item.bounds.translate(by).intersect(area)) {
                h.point([clip.x0, clip.y0]);
                h.point([clip.x1, clip.y1]);
            }
        }
        out.push(Seen {
            key: h.finish(),
            item: i as u32,
            shows,
        });
    }
    out
}

fn compare(old: &[Item], new: &[Item], area: PxRect, by: [i32; 2]) -> Changes {
    let (old, new) = (seen(old, area, by), seen(new, area, [0, 0]));
    let mut changes = Changes::default();
    let head = old
        .iter()
        .zip(&new)
        .take_while(|(a, b)| a.key == b.key)
        .count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a.key == b.key)
        .count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    let (kept_old, kept_new) = common(old, new);
    for (list, kept, out) in [
        (old, kept_old, &mut changes.old),
        (new, kept_new, &mut changes.new),
    ] {
        for (s, kept) in list.iter().zip(kept) {
            if !kept {
                out.push(s.item);
                changes.areas.push(s.shows);
            }
        }
    }
    changes
}

/// Which items of each list belong to a long run they have in common.
fn common(old: &[Seen], new: &[Seen]) -> (Vec<bool>, Vec<bool>) {
    let mut kept = (vec![false; old.len()], vec![false; new.len()]);
    if old.is_empty() || new.is_empty() {
        return kept;
    }
    // Where each key is in `old`, in order; twins pair up first to first.
    let mut places: Vec<(u64, u32)> = (0..).zip(old).map(|(i, s)| (s.key, i)).collect();
    places.sort_unstable();
    let mut next: HashMap<u64, usize> = HashMap::new();
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    for (j, s) in (0..).zip(new) {
        let first = places.partition_point(|p| p.0 < s.key);
        let at = next.entry(s.key).or_insert(first);
        if let Some(&(key, i)) = places.get(*at)
            && key == s.key
        {
            *at += 1;
            pairs.push((i, j));
        }
    }
    // The longest rising run of `old` positions (patience sorting).
    let mut tops: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    for (n, (i, _)) in pairs.iter().enumerate() {
        let pile = tops.partition_point(|t| pairs[*t].0 < *i);
        before.push(pile.checked_sub(1).map(|p| tops[p]));
        if pile == tops.len() {
            tops.push(n);
        } else {
            tops[pile] = n;
        }
    }
    let mut at = tops.last().copied();
    while let Some(n) = at {
        let (i, j) = pairs[n];
        kept.0[i as usize] = true;
        kept.1[j as usize] = true;
        at = before[n];
    }
    kept
}

/// Clip rectangles whose items mostly moved the same way, busiest first.
fn scrolls(changes: &Changes, old: &[Item], new: &[Item]) -> Vec<(PxRect, [i32; 2])> {
    /// `None` once a second item looks the same: no telling which is which.
    type Places = HashMap<(PxRect, u64), Option<[i32; 2]>>;
    fn places(list: &[u32], items: &[Item]) -> Places {
        let mut out = Places::new();
        for i in list {
            let item = &items[*i as usize];
            out.entry((item.clip, item.key))
                .and_modify(|at| *at = None)
                .or_insert(Some(item.anchor));
        }
        out
    }
    let was = places(&changes.old, old);
    let mut votes: HashMap<(PxRect, [i32; 2]), u32> = HashMap::new();
    for (key, now) in places(&changes.new, new) {
        if let (Some(now), Some(Some(then))) = (now, was.get(&key)) {
            let by = [now[0] - then[0], now[1] - then[1]];
            if by != [0, 0] {
                *votes.entry((key.0, by)).or_default() += 1;
            }
        }
    }
    let mut out: Vec<_> = votes
        .into_iter()
        .filter(|((area, _), n)| *n >= 3 && area.area() >= WORTH_SHIFTING)
        .collect();
    out.sort_by_key(|((area, by), n)| (std::cmp::Reverse(*n), area.x0, area.y0, *by));
    out.into_iter().map(|(found, _)| found).take(8).collect()
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
