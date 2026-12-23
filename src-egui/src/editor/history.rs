//! Undo/redo: each step is a list of `(start, removed, inserted)` records,
//! replayed backwards to undo. Consecutive typing coalesces into one step
//! until a newline, a caret jump, or `seal()`.

use super::buffer::{Buffer, Pos, Selection, Splice};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub start: Pos,
    pub removed: String,
    pub inserted: String,
}

#[derive(Debug, Clone)]
struct Step {
    records: Vec<Record>,
    before: Selection,
    after: Selection,
    /// The other cursors on either side.
    others: [Vec<Selection>; 2],
    /// Content ids on either side, for the dirty flag.
    id_before: u64,
    id_after: u64,
    /// Typing that a following keystroke may extend.
    open: bool,
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    next_id: u64,
    /// The last push extended an open step.
    extended: bool,
}

/// What an undo or redo did, for the caller to apply to the doc.
pub struct Replay {
    pub selection: Selection,
    pub others: Vec<Selection>,
    pub content_id: u64,
    pub splices: Vec<Splice>,
}

const MAX_STEPS: usize = 1000;

impl History {
    pub fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Stop the open typing step from absorbing further keystrokes.
    pub fn seal(&mut self) {
        if let Some(s) = self.undo.last_mut() {
            s.open = false;
        }
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Record an applied edit. `typing` marks a plain single-line insert
    /// that may coalesce with the previous one. Returns the new content id.
    pub fn push(
        &mut self,
        records: Vec<Record>,
        before: Selection,
        after: Selection,
        id_before: u64,
        typing: bool,
    ) -> u64 {
        self.redo.clear();
        let id_after = self.fresh_id();
        if typing
            && let [rec] = records.as_slice()
            && let Some(prev) = self.undo.last_mut()
            && prev.open
            && prev.id_after == id_before
            && let Some(last) = prev.records.last_mut()
            && last.removed.is_empty()
            && rec.removed.is_empty()
            && Buffer::pos_after(last.start, &last.inserted) == rec.start
            && !rec.inserted.contains('\n')
            // A word boundary closes the step.
            && (!last.inserted.ends_with(' ') || rec.inserted.starts_with(' '))
        {
            last.inserted.push_str(&rec.inserted);
            prev.after = after;
            prev.id_after = id_after;
            self.extended = true;
            return id_after;
        }
        // The same at several cursors, which stay in one step.
        if typing
            && records.len() > 1
            && let Some(prev) = self.undo.last_mut()
            && prev.open
            && prev.id_after == id_before
            && prev.records.len() >= records.len()
            && records
                .iter()
                .zip(&prev.records[prev.records.len() - records.len()..])
                .all(|(rec, last)| {
                    rec.removed.is_empty()
                        && !rec.inserted.contains('\n')
                        && (!last.inserted.ends_with(' ') || rec.inserted.starts_with(' '))
                })
        {
            prev.records.extend(records);
            prev.after = after;
            prev.id_after = id_after;
            self.extended = true;
            return id_after;
        }
        self.extended = false;
        self.seal();
        self.undo.push(Step {
            records,
            before,
            after,
            others: Default::default(),
            id_before,
            id_after,
            open: typing,
        });
        if self.undo.len() > MAX_STEPS {
            self.undo.remove(0);
        }
        id_after
    }

    /// Make the last two steps one.
    pub fn join(&mut self) {
        if self.undo.len() > 1
            && let Some(last) = self.undo.pop()
            && let Some(step) = self.undo.last_mut()
        {
            step.records.extend(last.records);
            step.after = last.after;
            step.id_after = last.id_after;
            let [_, others] = last.others;
            step.others[1] = others;
            step.open = false;
        }
    }

    /// Where the other cursors were around the edit just pushed.
    pub fn others(&mut self, before: &[Selection], after: &[Selection]) {
        if let Some(step) = self.undo.last_mut() {
            if !std::mem::take(&mut self.extended) {
                step.others[0] = before.to_vec();
            }
            step.others[1] = after.to_vec();
        }
    }

    /// Replace a clean baseline without dropping an undone local edit.
    /// Redo must recreate the original edited text, even if an external
    /// writer replaced the entire file or changed the number of lines.
    pub fn replace_baseline(
        &mut self,
        old: &mut Buffer,
        new: &Buffer,
        before: Selection,
        after: Selection,
        id: u64,
    ) -> u64 {
        let mut redo = std::mem::take(&mut self.redo);
        let replacement = Record {
            start: Pos::default(),
            removed: old.lines().join("\n"),
            inserted: new.lines().join("\n"),
        };
        if let Some(next) = redo.last_mut() {
            for r in &next.records {
                let end = Buffer::pos_after(r.start, &r.removed);
                old.replace(r.start, end, &r.inserted);
            }
            next.records = vec![Record {
                start: Pos::default(),
                removed: replacement.inserted.clone(),
                inserted: old.lines().join("\n"),
            }];
            next.before = after;
        }
        let saved = self.push(vec![replacement], before, after, id, false);
        if let Some(next) = redo.last_mut() {
            next.id_before = saved;
        }
        self.redo = redo;
        // Atomic saves by an agent can replace a large file hundreds of
        // times. Bound retained snapshots as well as the number of steps.
        let mut bytes = 0;
        let keep = self
            .undo
            .iter()
            .rev()
            .take_while(|step| {
                bytes += step
                    .records
                    .iter()
                    .map(|r| r.removed.len() + r.inserted.len())
                    .sum::<usize>();
                bytes <= 32 * 1024 * 1024
            })
            .count()
            .max(1);
        self.undo.drain(..self.undo.len().saturating_sub(keep));
        saved
    }

    pub fn undo(&mut self, buf: &mut Buffer) -> Option<Replay> {
        let step = self.undo.pop()?;
        let mut splices = Vec::new();
        for r in step.records.iter().rev() {
            let end = Buffer::pos_after(r.start, &r.inserted);
            splices.push(buf.replace(r.start, end, &r.removed).1);
        }
        let replay = Replay {
            selection: step.before,
            others: step.others[0].clone(),
            content_id: step.id_before,
            splices,
        };
        let mut step = step;
        step.open = false;
        self.redo.push(step);
        Some(replay)
    }

    pub fn redo(&mut self, buf: &mut Buffer) -> Option<Replay> {
        let step = self.redo.pop()?;
        let mut splices = Vec::new();
        for r in &step.records {
            let end = Buffer::pos_after(r.start, &r.removed);
            splices.push(buf.replace(r.start, end, &r.inserted).1);
        }
        let replay = Replay {
            selection: step.after,
            others: step.others[1].clone(),
            content_id: step.id_after,
            splices,
        };
        self.undo.push(step);
        Some(replay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply `text` at `at` and record it, the way the editor does.
    fn type_at(b: &mut Buffer, h: &mut History, id: &mut u64, at: Pos, text: &str) -> Pos {
        let (end, _) = b.replace(at, at, text);
        *id = h.push(
            vec![Record {
                start: at,
                removed: String::new(),
                inserted: text.into(),
            }],
            Selection::caret(at),
            Selection::caret(end),
            *id,
            true,
        );
        end
    }

    #[test]
    fn typing_coalesces_and_undo_redo_round_trip() {
        let mut b = Buffer::from_text("");
        let mut h = History::default();
        let mut id = 0;
        let mut p = Pos::default();
        for c in ["f", "n", " "] {
            p = type_at(&mut b, &mut h, &mut id, p, c);
        }
        // The space closed the word: "x" starts a new step.
        type_at(&mut b, &mut h, &mut id, p, "x");
        assert_eq!(b.to_text(), "fn x");
        let r = h.undo(&mut b).unwrap();
        assert_eq!(b.to_text(), "fn ");
        assert_eq!(r.selection.head, Pos::new(0, 3));
        h.undo(&mut b).unwrap();
        assert_eq!(b.to_text(), "");
        assert_eq!(h.undo(&mut b).map(|_| ()), None);
        assert_eq!(h.redo(&mut b).unwrap().content_id, 3);
        assert_eq!(b.to_text(), "fn ");
        h.redo(&mut b).unwrap();
        assert_eq!(b.to_text(), "fn x");
        assert!(!h.can_redo());
    }

    #[test]
    fn multi_record_steps_undo_in_reverse() {
        let mut h = History::default();
        // A replace-all: records hold positions as applied, left to right.
        let mut b = Buffer::from_text("a a a");
        let mut recs = Vec::new();
        for (shift, col) in [0, 2, 4].into_iter().enumerate() {
            let s = Pos::new(0, col + shift);
            b.replace(s, Pos::new(0, s.col + 1), "bb");
            recs.push(Record {
                start: s,
                removed: "a".into(),
                inserted: "bb".into(),
            });
        }
        assert_eq!(b.to_text(), "bb bb bb");
        h.push(recs, Selection::default(), Selection::default(), 0, false);
        h.undo(&mut b).unwrap();
        assert_eq!(b.to_text(), "a a a");
        h.redo(&mut b).unwrap();
        assert_eq!(b.to_text(), "bb bb bb");
    }

    #[test]
    fn newline_never_coalesces() {
        let mut b = Buffer::from_text("");
        let mut h = History::default();
        let mut id = 0;
        let p = type_at(&mut b, &mut h, &mut id, Pos::default(), "a");
        type_at(&mut b, &mut h, &mut id, p, "\n");
        h.undo(&mut b);
        assert_eq!(b.to_text(), "a");
    }
}
