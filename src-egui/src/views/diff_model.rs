//! Pure diff-viewer model: unified/split row layout with expandable gaps
//! between hunks, side-by-side line pairing,
//! word-level intra-line change spans, and unified diffs built from two
//! texts (checkpoint previews). No egui here, so it's all unit-tested.

use std::collections::HashSet;
use std::ops::Range;

use claudette::model::diff::{DiffHunk, DiffLine, DiffLineType, FileDiff};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline, group_diff_ops};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Unified,
    Split,
}

/// One virtualized row of the diff table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// `@@ … @@` banner of hunk `h`.
    Hunk(usize),
    /// Collapsed unchanged lines before hunk `next` (`next == hunks.len()`:
    /// after the last hunk). `hidden` lines, new side from `new_from` (1-based).
    Gap {
        next: usize,
        hidden: u32,
        new_from: u32,
        old_from: u32,
    },
    /// Unified: line `l` of hunk `h`.
    Line { h: usize, l: usize },
    /// Split: a left/right pair inside hunk `h`.
    Pair {
        h: usize,
        left: Option<usize>,
        right: Option<usize>,
    },
    /// An expanded context line (both sides), from the full new text.
    Context { old: u32, new: u32 },
}

/// Removed lines buffer and pair 1:1 with the added lines that follow;
/// context flushes the buffer onto both sides.
pub fn pair_lines(lines: &[DiffLine]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut rows = Vec::new();
    let mut removed: std::collections::VecDeque<usize> = Default::default();
    for (i, l) in lines.iter().enumerate() {
        match l.line_type {
            DiffLineType::Removed => removed.push_back(i),
            DiffLineType::Added => rows.push((removed.pop_front(), Some(i))),
            DiffLineType::Context => {
                rows.extend(removed.drain(..).map(|r| (Some(r), None)));
                rows.push((Some(i), Some(i)));
            }
        }
    }
    rows.extend(removed.drain(..).map(|r| (Some(r), None)));
    rows
}

/// Words, whitespace runs, and single punctuation characters.
fn word_tokens(s: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let class = |c: char| {
            if c.is_alphanumeric() || c == '_' {
                0
            } else if c.is_whitespace() {
                1
            } else {
                2
            }
        };
        let k = class(c);
        let mut end = i + c.len_utf8();
        if k != 2 {
            while let Some(&(j, d)) = it.peek() {
                if class(d) != k {
                    break;
                }
                end = j + d.len_utf8();
                it.next();
            }
        }
        out.push((i, &s[i..end]));
    }
    out
}

fn merge(mut v: Vec<Range<usize>>) -> Vec<Range<usize>> {
    v.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in v {
        match out.last_mut() {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// Changed byte ranges on each side of a removed/added line pair, from a
/// word-level diff. Pairs that share almost nothing get no spans (the
/// whole-line wash already says "rewritten").
pub fn word_spans(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let a = word_tokens(old);
    let b = word_tokens(new);
    let at: Vec<&str> = a.iter().map(|t| t.1).collect();
    let bt: Vec<&str> = b.iter().map(|t| t.1).collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(20);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &at, &bt, Some(deadline));
    let tok_range =
        |toks: &[(usize, &str)], r: Range<usize>, total: usize| -> Option<Range<usize>> {
            if r.is_empty() {
                return None;
            }
            let s = toks[r.start].0;
            let e = toks.get(r.end).map(|t| t.0).unwrap_or(total);
            Some(s..e)
        };
    let (mut ra, mut rb) = (Vec::new(), Vec::new());
    let mut same = 0usize;
    for op in &ops {
        match *op {
            DiffOp::Equal { old_index, len, .. } => {
                same += at[old_index..old_index + len]
                    .iter()
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| t.len())
                    .sum::<usize>();
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => ra.extend(tok_range(&a, old_index..old_index + old_len, old.len())),
            DiffOp::Insert {
                new_index, new_len, ..
            } => rb.extend(tok_range(&b, new_index..new_index + new_len, new.len())),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                ra.extend(tok_range(&a, old_index..old_index + old_len, old.len()));
                rb.extend(tok_range(&b, new_index..new_index + new_len, new.len()));
            }
        }
    }
    let longest = old.trim().len().max(new.trim().len()).max(1);
    if same * 5 < longest {
        return (Vec::new(), Vec::new());
    }
    (merge(ra), merge(rb))
}

/// Precomputed per-diff data: word spans for every paired line.
#[derive(Debug, Clone, Default)]
pub struct DiffModel {
    /// `spans[h][l]`: changed byte ranges inside line `l` of hunk `h`.
    pub spans: Vec<Vec<Vec<Range<usize>>>>,
    /// `pairs[h]`: split rows of hunk `h`.
    pub pairs: Vec<Vec<(Option<usize>, Option<usize>)>>,
}

impl DiffModel {
    pub fn new(diff: &FileDiff) -> Self {
        let mut spans = Vec::with_capacity(diff.hunks.len());
        let mut pairs = Vec::with_capacity(diff.hunks.len());
        for h in &diff.hunks {
            let p = pair_lines(&h.lines);
            let mut s = vec![Vec::new(); h.lines.len()];
            for &(l, r) in &p {
                if let (Some(l), Some(r)) = (l, r)
                    && h.lines[l].line_type == DiffLineType::Removed
                    && h.lines[r].line_type == DiffLineType::Added
                {
                    let (a, b) = word_spans(&h.lines[l].content, &h.lines[r].content);
                    s[l] = a;
                    s[r] = b;
                }
            }
            spans.push(s);
            pairs.push(p);
        }
        Self { spans, pairs }
    }
}

/// `(old_start, old_count, new_start, new_count)` of a hunk, from its lines.
pub fn hunk_extent(h: &DiffHunk) -> (u32, u32, u32, u32) {
    let old = h
        .lines
        .iter()
        .filter(|l| l.line_type != DiffLineType::Added)
        .count() as u32;
    let new = h
        .lines
        .iter()
        .filter(|l| l.line_type != DiffLineType::Removed)
        .count() as u32;
    (h.old_start, old, h.new_start, new)
}

/// Lay out rows. `new_total`: line count of the full new text when known
/// (enables the trailing gap and expansion); `expanded`: gap indices
/// (`Row::Gap::next`) the user opened.
pub fn rows(
    diff: &FileDiff,
    model: &DiffModel,
    mode: Mode,
    new_total: Option<u32>,
    expanded: &HashSet<usize>,
) -> Vec<Row> {
    let mut out = Vec::new();
    // Next unshown line on each side (1-based).
    let (mut old_next, mut new_next) = (1u32, 1u32);
    let gap = |out: &mut Vec<Row>, next: usize, old_next: u32, new_next: u32, new_end: u32| {
        if new_end <= new_next {
            return;
        }
        let hidden = new_end - new_next;
        if expanded.contains(&next) && new_total.is_some() {
            out.extend((0..hidden).map(|k| Row::Context {
                old: old_next + k,
                new: new_next + k,
            }));
        } else {
            out.push(Row::Gap {
                next,
                hidden,
                new_from: new_next,
                old_from: old_next,
            });
        }
    };
    for (hi, h) in diff.hunks.iter().enumerate() {
        let (os, oc, ns, nc) = hunk_extent(h);
        // `@@ -0,0` (new file) starts at line 1 on the new side.
        let new_start = ns.max(1);
        gap(&mut out, hi, old_next, new_next, new_start);
        out.push(Row::Hunk(hi));
        match mode {
            Mode::Unified => out.extend((0..h.lines.len()).map(|l| Row::Line { h: hi, l })),
            Mode::Split => out.extend(model.pairs[hi].iter().map(|&(left, right)| Row::Pair {
                h: hi,
                left,
                right,
            })),
        }
        old_next = os.max(1) + oc;
        new_next = new_start + nc;
    }
    if let Some(total) = new_total
        && !diff.hunks.is_empty()
    {
        gap(&mut out, diff.hunks.len(), old_next, new_next, total + 1);
    }
    out
}

/// Row indices of hunk banners (Prev/Next Hunk navigation).
pub fn hunk_rows(rows: &[Row]) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, Row::Hunk(_)))
        .map(|(i, _)| i)
        .collect()
}

/// The hunk row after (or before) `current_top`, wrapping.
pub fn step_hunk(hunks: &[usize], current_top: usize, forward: bool) -> Option<usize> {
    if forward {
        hunks
            .iter()
            .copied()
            .find(|&r| r > current_top)
            .or(hunks.first().copied())
    } else {
        hunks
            .iter()
            .rev()
            .copied()
            .find(|&r| r < current_top)
            .or(hunks.last().copied())
    }
}

fn lines_of(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// A unified diff of two texts with 3 lines of context, shaped like
/// `claudette::diff::parse_unified_diff`'s output.
pub fn unified_from_texts(path: &str, old: &str, new: &str) -> FileDiff {
    let a = lines_of(old);
    let b = lines_of(new);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(deadline));
    let mut hunks = Vec::new();
    for group in group_diff_ops(ops, 3) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let (os, ns) = (first.old_range().start, first.new_range().start);
        let (oe, ne) = (last.old_range().end, last.new_range().end);
        let (ol, nl) = (oe - os, ne - ns);
        let header = format!(
            "@@ -{},{} +{},{} @@",
            if ol == 0 { os } else { os + 1 },
            ol,
            if nl == 0 { ns } else { ns + 1 },
            nl
        );
        let mut lines = Vec::new();
        for op in &group {
            let (tag, or, nr) = op.as_tag_tuple();
            use similar::DiffTag;
            match tag {
                DiffTag::Equal => {
                    for (k, i) in or.clone().enumerate() {
                        lines.push(DiffLine {
                            line_type: DiffLineType::Context,
                            content: a[i].to_string(),
                            old_line_number: Some(i as u32 + 1),
                            new_line_number: Some((nr.start + k) as u32 + 1),
                        });
                    }
                }
                DiffTag::Delete | DiffTag::Insert | DiffTag::Replace => {
                    for i in or.clone() {
                        lines.push(DiffLine {
                            line_type: DiffLineType::Removed,
                            content: a[i].to_string(),
                            old_line_number: Some(i as u32 + 1),
                            new_line_number: None,
                        });
                    }
                    for i in nr.clone() {
                        lines.push(DiffLine {
                            line_type: DiffLineType::Added,
                            content: b[i].to_string(),
                            old_line_number: None,
                            new_line_number: Some(i as u32 + 1),
                        });
                    }
                }
            }
        }
        hunks.push(DiffHunk {
            old_start: if ol == 0 { os as u32 } else { os as u32 + 1 },
            new_start: if nl == 0 { ns as u32 } else { ns as u32 + 1 },
            header,
            lines,
        });
    }
    FileDiff {
        path: path.to_string(),
        hunks,
        is_binary: false,
    }
}

/// `(additions, deletions)` of a parsed diff.
pub fn churn(diff: &FileDiff) -> (u32, u32) {
    let mut add = 0;
    let mut del = 0;
    for h in &diff.hunks {
        for l in &h.lines {
            match l.line_type {
                DiffLineType::Added => add += 1,
                DiffLineType::Removed => del += 1,
                DiffLineType::Context => {}
            }
        }
    }
    (add, del)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> FileDiff {
        claudette::diff::parse_unified_diff(raw, "x")
    }

    const TWO_HUNKS: &str = "diff --git a/x b/x\n--- a/x\n+++ b/x\n\
@@ -2,3 +2,3 @@\n b\n-c\n+C\n d\n\
@@ -10,3 +10,4 @@\n j\n k\n+k2\n l\n";

    #[test]
    fn pairs_removed_with_following_added() {
        let fd =
            parse("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,4 +1,3 @@\n a\n-b\n-c\n+B\n d\n");
        let p = pair_lines(&fd.hunks[0].lines);
        // a | -b/+B | -c/∅ | d
        assert_eq!(
            p,
            vec![
                (Some(0), Some(0)),
                (Some(1), Some(3)),
                (Some(2), None),
                (Some(4), Some(4))
            ]
        );
    }

    #[test]
    fn unified_and_split_rows_with_gaps() {
        let fd = parse(TWO_HUNKS);
        let m = DiffModel::new(&fd);
        let none = HashSet::new();
        let u = rows(&fd, &m, Mode::Unified, Some(14), &none);
        assert_eq!(
            u[0],
            Row::Gap {
                next: 0,
                hidden: 1,
                new_from: 1,
                old_from: 1
            }
        );
        assert_eq!(u[1], Row::Hunk(0));
        // Lines 5..=9 hidden between the hunks.
        assert!(u.contains(&Row::Gap {
            next: 1,
            hidden: 5,
            new_from: 5,
            old_from: 5
        }));
        // Trailing gap: hunk 2 ends at new line 13, the file has 14.
        assert_eq!(
            u.last(),
            Some(&Row::Gap {
                next: 2,
                hidden: 1,
                new_from: 14,
                old_from: 13
            })
        );
        let s = rows(&fd, &m, Mode::Split, None, &none);
        let pairs = s.iter().filter(|r| matches!(r, Row::Pair { .. })).count();
        // Hunk 1: b, c/C, d = 3 rows; hunk 2: j, k, ∅/k2, l = 4 rows.
        assert_eq!(pairs, 7);
        assert_eq!(hunk_rows(&s).len(), 2);
    }

    #[test]
    fn expanding_a_gap_yields_context_rows() {
        let fd = parse(TWO_HUNKS);
        let m = DiffModel::new(&fd);
        let open: HashSet<usize> = [1].into_iter().collect();
        let u = rows(&fd, &m, Mode::Unified, Some(14), &open);
        let ctx: Vec<&Row> = u
            .iter()
            .filter(|r| matches!(r, Row::Context { .. }))
            .collect();
        assert_eq!(ctx.len(), 5);
        assert_eq!(ctx[0], &Row::Context { old: 5, new: 5 });
        assert_eq!(step_hunk(&hunk_rows(&u), 0, true), Some(1));
    }

    #[test]
    fn word_spans_highlight_only_the_change() {
        let (a, b) = word_spans("let total = 1;", "let total = 42;");
        assert_eq!(a, vec![12..13]);
        assert_eq!(b, vec![12..14]);
        let (a, b) = word_spans("foo(bar)", "foo(baz, qux)");
        assert_eq!(&"foo(bar)"[a[0].clone()], "bar");
        assert!(b.iter().any(|r| &"foo(baz, qux)"[r.clone()] == "baz, qux"));
        // Nothing in common: no intra-line spans.
        assert_eq!(word_spans("alpha", "omega"), (vec![], vec![]));
        // Multibyte safe.
        let (_, b) = word_spans("héllo wörld", "héllo wörlds");
        assert_eq!(&"héllo wörlds"[b[0].clone()], "wörlds");
    }

    #[test]
    fn model_spans_follow_pairs() {
        let fd = parse(TWO_HUNKS);
        let m = DiffModel::new(&fd);
        // Hunk 0: " b", "-c", "+C", " d": -c/+C share nothing → no spans.
        assert!(m.spans[0][1].is_empty());
        let fd =
            parse("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-let a = 1;\n+let a = 2;\n");
        let m = DiffModel::new(&fd);
        assert_eq!(m.spans[0][0], vec![8..9]);
        assert_eq!(m.spans[0][1], vec![8..9]);
    }

    #[test]
    fn unified_from_texts_matches_git_shape() {
        // Changes 8 lines apart stay separate hunks (git merges closer ones).
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";
        let new = "1\n2\n3\nfour\n5\n6\n7\n8\n9\n10\n11\n12\n13\n";
        let fd = unified_from_texts("f", old, new);
        assert_eq!(fd.hunks.len(), 2);
        assert_eq!(fd.hunks[0].header, "@@ -1,7 +1,7 @@");
        assert_eq!(churn(&fd), (2, 1));
        let added = fd.hunks[1]
            .lines
            .iter()
            .find(|l| l.line_type == DiffLineType::Added)
            .unwrap();
        assert_eq!(added.new_line_number, Some(13));
        assert_eq!(fd.hunks[1].header, "@@ -10,3 +10,4 @@");
        // A deleted file: everything removed, new side `+0,0`.
        let fd = unified_from_texts("f", "a\nb\n", "");
        assert_eq!(fd.hunks[0].header, "@@ -1,2 +0,0 @@");
        assert_eq!(churn(&fd), (0, 2));
        assert!(unified_from_texts("f", "same\n", "same\n").hunks.is_empty());
    }
}
