//! Git gutter: classify each buffer line against the base revision (`HEAD`
//! or the merge base, per `editor_git_gutter_base`), using `similar`.

use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarkKind {
    Add,
    Modify,
    /// Lines were removed just above this one (a red notch).
    DeleteAbove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineMark {
    /// Zero-based buffer line.
    pub line: usize,
    pub kind: MarkKind,
}

/// Gutter caps: past these the gutter is skipped.
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_LINES: usize = 20_000;

/// Which revision the gutter diffs against (`editor_git_gutter_base`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GutterBase {
    #[default]
    Head,
    MergeBase,
}

impl GutterBase {
    pub fn from_setting(v: Option<&str>) -> Self {
        if v == Some("merge_base") {
            Self::MergeBase
        } else {
            Self::Head
        }
    }

    pub fn as_setting(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::MergeBase => "merge_base",
        }
    }
}

fn split_lines(s: &str) -> Vec<&str> {
    // CRLF-normalize per line (a CRLF worktree against an LF blob must not
    // paint every line modified), and drop the empty tail after a final \n.
    let mut v: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// Classify `buffer`'s lines against `base`. Pure; bounded by a deadline so
/// a pathological diff degrades to a coarser (still correct) answer.
pub fn compute(base: &str, buffer: &str) -> Vec<LineMark> {
    let old = split_lines(base);
    let new = split_lines(buffer);
    let deadline = Instant::now() + Duration::from_millis(200);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(deadline));
    let last = new.len().saturating_sub(1);
    let mut out: Vec<LineMark> = Vec::new();
    for op in ops {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Insert {
                new_index, new_len, ..
            } => out.extend((new_index..new_index + new_len).map(|line| LineMark {
                line,
                kind: MarkKind::Add,
            })),
            DiffOp::Replace {
                new_index, new_len, ..
            } => out.extend((new_index..new_index + new_len).map(|line| LineMark {
                line,
                kind: MarkKind::Modify,
            })),
            DiffOp::Delete { new_index, .. } => {
                let line = new_index.min(last);
                if out
                    .last()
                    .is_none_or(|m| m.line != line || m.kind != MarkKind::DeleteAbove)
                {
                    out.push(LineMark {
                        line,
                        kind: MarkKind::DeleteAbove,
                    });
                }
            }
        }
    }
    out
}

/// First line of each contiguous change block (for Go → Next/Previous Change).
pub fn block_starts(marks: &[LineMark]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut prev: Option<usize> = None;
    for m in marks {
        if prev.is_none_or(|p| m.line > p + 1) {
            out.push(m.line);
        }
        prev = Some(m.line);
    }
    out.dedup();
    out
}

/// The next (or previous) change block start relative to `line`, wrapping.
pub fn next_change(marks: &[LineMark], line: usize, forward: bool) -> Option<usize> {
    let starts = block_starts(marks);
    if forward {
        starts
            .iter()
            .copied()
            .find(|&s| s > line)
            .or(starts.first().copied())
    } else {
        starts
            .iter()
            .rev()
            .copied()
            .find(|&s| s < line)
            .or(starts.last().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(base: &str, buf: &str) -> Vec<(usize, MarkKind)> {
        compute(base, buf)
            .into_iter()
            .map(|m| (m.line, m.kind))
            .collect()
    }

    #[test]
    fn classifies_add_modify_delete() {
        use MarkKind::*;
        assert_eq!(kinds("a\nb\nc\n", "a\nb\nc\n"), vec![]);
        assert_eq!(kinds("a\nc\n", "a\nb\nc\n"), vec![(1, Add)]);
        assert_eq!(kinds("a\nb\nc\n", "a\nB\nc\n"), vec![(1, Modify)]);
        assert_eq!(kinds("a\nb\nc\n", "a\nc\n"), vec![(1, DeleteAbove)]);
        // Deleting the tail clamps the notch onto the last surviving line.
        assert_eq!(kinds("a\nb\nc\n", "a\n"), vec![(0, DeleteAbove)]);
        // A brand-new file: everything is added.
        assert_eq!(kinds("", "x\ny\n"), vec![(0, Add), (1, Add)]);
    }

    #[test]
    fn crlf_buffer_against_lf_base_is_clean() {
        assert!(compute("a\nb\n", "a\r\nb\r\n").is_empty());
    }

    #[test]
    fn navigates_change_blocks() {
        let marks = compute("1\n2\n3\n4\n5\n6\n", "1\nX\n3\n4\nY\nZ\n");
        assert_eq!(block_starts(&marks), vec![1, 4]);
        assert_eq!(next_change(&marks, 0, true), Some(1));
        assert_eq!(next_change(&marks, 1, true), Some(4));
        assert_eq!(next_change(&marks, 5, true), Some(1));
        assert_eq!(next_change(&marks, 4, false), Some(1));
        assert_eq!(next_change(&marks, 0, false), Some(4));
        assert_eq!(
            GutterBase::from_setting(Some("merge_base")).as_setting(),
            "merge_base"
        );
        assert_eq!(GutterBase::from_setting(None), GutterBase::Head);
    }
}
