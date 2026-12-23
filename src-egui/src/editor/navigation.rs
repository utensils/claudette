//! One-based ranges coming from transcript file links. Diffs and
//! "open in editor" still move the caret without extending the selection.
use super::{Doc, Pos, Reveal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    Caret(usize),
    /// Zero-based, in characters.
    At(Pos),
    Select {
        first: usize,
        column: Option<usize>,
        last: usize,
        end_column: Option<usize>,
    },
}

impl Doc {
    pub fn jump(&mut self, jump: Jump) {
        self.preview = false;
        if !self.source_visible() {
            self.pending_jump = Some(jump);
            return;
        }
        self.pending_jump = None;
        match jump {
            Jump::Caret(line) => self.go_to_line(line, None),
            Jump::At(at) => {
                self.move_to(at, false);
                self.reveal = Some(Reveal::Center(self.sel.head.line));
            }
            Jump::Select {
                first,
                column,
                last,
                end_column,
            } => {
                let start = self.link_pos(first, column.or(Some(1)));
                let end = self.link_pos(last.max(first), end_column).max(start);
                self.move_to(start, false);
                self.sel.head = end;
                self.link_highlight = Some(self.sel);
                self.reveal = Some(Reveal::Center(start.line.midpoint(end.line)));
            }
        }
    }

    fn link_pos(&self, row: usize, col: Option<usize>) -> Pos {
        let line = row.saturating_sub(1).min(self.buf.line_count() - 1);
        let mut units = col.map_or(usize::MAX, |n| n.saturating_sub(1));
        // Offsets count UTF-16 units. Never split a surrogate pair.
        let column = self
            .buf
            .line(line)
            .chars()
            .take_while(|c| {
                if let Some(next) = units.checked_sub(c.len_utf16()) {
                    units = next;
                    true
                } else {
                    false
                }
            })
            .count();
        Pos::new(line, column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_link_clamps_utf16_positions_and_selects_the_requested_lines() {
        let mut d = Doc::new("ws", "a.rs");
        d.load("top\n🦀tail\nmiddle\nlast");
        d.preview = true;
        d.jump(Jump::Select {
            first: 2,
            column: Some(3),
            last: 3,
            end_column: Some(4),
        });
        assert!(!d.preview);
        assert_eq!(d.selected_text(), "tail\nmid");
        d.jump(Jump::Select {
            first: 9,
            column: None,
            last: 2,
            end_column: None,
        });
        assert_eq!(d.selected_text(), "last");
        d.jump(Jump::Caret(2));
        assert_eq!(d.sel.head, Pos::new(1, 0));
        assert!(d.sel.is_empty());
    }
}
