//! The places a snippet leaves to fill in. Tab goes to the next one, and the
//! places move along with what is typed.

use egui::{Key, Modifiers};

use super::super::buffer::{Buffer, Pos, Selection};
use super::super::cursors::Moved;
use super::super::{Doc, Reveal};

pub struct Stops {
    all: Vec<Vec<(Pos, Pos)>>,
    at: usize,
}

/// Where character `n` of `text` is, when `text` starts at `base`.
fn pos_in(base: Pos, text: &str, n: usize) -> Pos {
    let head: String = text.chars().take(n).collect();
    Buffer::pos_after(base, &head)
}

impl Stops {
    pub fn new(base: Pos, text: &str, stops: &[Vec<(usize, usize)>]) -> Self {
        let place = |&(a, b): &(usize, usize)| (pos_in(base, text, a), pos_in(base, text, b));
        Self {
            all: stops
                .iter()
                .map(|s| s.iter().map(place).collect())
                .collect(),
            at: 0,
        }
    }

    pub fn current(&self) -> Vec<Selection> {
        let select = |&(anchor, head): &(Pos, Pos)| Selection { anchor, head };
        self.all[self.at].iter().map(select).collect()
    }

    pub fn is_last(&self) -> bool {
        self.at + 1 == self.all.len()
    }

    /// Text typed where two places touch belongs to the current one.
    pub fn moved(&mut self, m: &Moved) {
        for (i, stop) in self.all.iter_mut().enumerate() {
            let (start, end) = (i > self.at, i >= self.at);
            for (a, b) in stop {
                (*a, *b) = (m.at(*a, start), m.at(*b, end));
                *b = (*b).max(*a);
            }
        }
    }

    fn holds(&self, sels: &[Selection]) -> bool {
        let inside = |s: &Selection| {
            let (a, b) = s.range();
            self.all[self.at].iter().any(|p| p.0 <= a && b <= p.1)
        };
        sels.iter().all(inside)
    }
}

impl Doc {
    /// The text a snippet left to be replaced is still there, and selected.
    pub fn on_placeholder(&self) -> bool {
        let filled = |s: &Selection| !s.is_empty();
        let sels = self.all();
        sels.iter().all(filled)
            && self
                .intel
                .stops
                .as_ref()
                .is_some_and(|s| s.current() == sels)
    }

    /// Tab, ⇧Tab and Escape, while a snippet is being filled in.
    pub fn stop_key(&mut self, key: Key, m: Modifiers) -> bool {
        let sels = self.all();
        let Some(stops) = self.intel.stops.as_mut() else {
            return false;
        };
        if !stops.holds(&sels) {
            // The caret is elsewhere, so the snippet is done.
            self.intel.stops = None;
            return false;
        }
        let forward = match key {
            Key::Tab if m == Modifiers::NONE => true,
            Key::Tab if m == Modifiers::SHIFT => false,
            Key::Escape if m == Modifiers::NONE => {
                self.intel.stops = None;
                let head = self.sel.head;
                self.move_to(head, false);
                return true;
            }
            _ => return false,
        };
        if forward {
            stops.at += 1;
        } else {
            stops.at = stops.at.saturating_sub(1);
        }
        let next = stops.current();
        if stops.is_last() {
            self.intel.stops = None;
        }
        self.history.seal();
        self.select_many(next);
        self.reveal = Some(Reveal::Caret);
        true
    }
}
