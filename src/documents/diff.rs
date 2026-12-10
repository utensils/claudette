//! Line diffs between versions (D7): over visible text for the review view,
//! over HTML source for the HTML mode and for every `+N −M` summary.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp as SimOp, capture_diff_slices_deadline};

use crate::model::{DiffOp, DiffRow, DiffStats};

/// Past this many lines (both sides together) a diff is reported as counts
/// only, so the UI never receives a huge row list.
pub const MAX_DIFF_LINES: usize = 20_000;

/// Past this many rows in the hunks (changed lines plus kept context) a diff
/// is reported as counts only. [`MAX_DIFF_LINES`] bounds the input, not the
/// output: 20,000 changed lines would still send 20,000 rows.
pub const MAX_DIFF_ROWS: usize = 4_000;

/// Past this many bytes of row text in the hunks a diff is reported as counts
/// only. Minified HTML is one line per side, so a row count alone would let
/// two 5 MB rows through.
pub const MAX_DIFF_BYTES: usize = 1_000_000;

/// Unchanged lines kept on each side of a change in hunks.
pub const CONTEXT_LINES: usize = 3;

/// Upper bound on Myers time; past it `similar` returns a coarser but still
/// correct diff.
const DIFF_DEADLINE: Duration = Duration::from_secs(1);

/// Lines in `text`, counted the way the diff splits them.
pub fn line_count(text: &str) -> u32 {
    split(text).len().try_into().unwrap_or(u32::MAX)
}

fn split(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

fn ops<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<SimOp> {
    capture_diff_slices_deadline(
        Algorithm::Myers,
        old,
        new,
        Some(Instant::now() + DIFF_DEADLINE),
    )
}

/// Lines added and removed going from `old` to `new`. Exact up to
/// [`MAX_DIFF_LINES`]; beyond that, lines are counted as multisets.
pub fn stats(old: &str, new: &str) -> DiffStats {
    let (a, b) = (split(old), split(new));
    if a.len() + b.len() > MAX_DIFF_LINES {
        return multiset_stats(&a, &b);
    }
    let mut s = DiffStats::default();
    for op in ops(&a, &b) {
        let (_, old_r, new_r) = op.as_tag_tuple();
        if !matches!(op, SimOp::Equal { .. }) {
            s.removed += old_r.len() as u64;
            s.added += new_r.len() as u64;
        }
    }
    s
}

fn multiset_stats(a: &[&str], b: &[&str]) -> DiffStats {
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for l in a {
        *counts.entry(l).or_default() += 1;
    }
    for l in b {
        *counts.entry(l).or_default() -= 1;
    }
    let mut s = DiffStats::default();
    for n in counts.values() {
        if *n > 0 {
            s.removed += *n as u64;
        } else {
            s.added += n.unsigned_abs();
        }
    }
    s
}

/// A diff for display, or `None` when it is over a cap (see [`render`]).
/// Unchanged runs are cut to [`CONTEXT_LINES`] either side of a change,
/// splitting into hunks where the gap is wider.
pub fn hunks(old: &str, new: &str) -> Option<(DiffStats, Vec<Vec<DiffRow>>)> {
    let (stats, hunks) = render(old, new);
    hunks.map(|h| (stats, h))
}

#[cfg(test)]
thread_local! {
    /// Rows `render` materialised on this thread, so a test can observe that
    /// a capped diff stops building them.
    static ROWS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One pass over the diff: the exact counts, and the rows to display or
/// `None` when the diff is over [`MAX_DIFF_LINES`] input lines, or over
/// [`MAX_DIFF_ROWS`] rows or [`MAX_DIFF_BYTES`] bytes of row text. Past the
/// output caps it stops building rows and only keeps counting, so the work
/// is bounded by the input, not by what a reader could never see.
pub fn render(old: &str, new: &str) -> (DiffStats, Option<Vec<Vec<DiffRow>>>) {
    let (a, b) = (split(old), split(new));
    if a.len() + b.len() > MAX_DIFF_LINES {
        return (multiset_stats(&a, &b), None);
    }
    let mut rows = Vec::new();
    let mut s = DiffStats::default();
    // Changed rows are always kept, so they alone can pass the caps early.
    let (mut changed_rows, mut changed_bytes) = (0usize, 0usize);
    let mut capped = false;
    let push = |rows: &mut Vec<DiffRow>, row: DiffRow| {
        #[cfg(test)]
        ROWS_BUILT.with(|c| c.set(c.get() + 1));
        rows.push(row);
    };
    for op in ops(&a, &b) {
        let (_, old_r, new_r) = op.as_tag_tuple();
        if let SimOp::Equal { .. } = op {
            if !capped {
                for (i, j) in old_r.zip(new_r) {
                    push(
                        &mut rows,
                        DiffRow {
                            op: DiffOp::Eq,
                            old_line: Some(i as u32 + 1),
                            new_line: Some(j as u32 + 1),
                            text: a[i].to_string(),
                        },
                    );
                }
            }
            continue;
        }
        s.removed += old_r.len() as u64;
        s.added += new_r.len() as u64;
        if capped {
            continue;
        }
        changed_rows += old_r.len() + new_r.len();
        changed_bytes += old_r.clone().map(|i| a[i].len()).sum::<usize>()
            + new_r.clone().map(|j| b[j].len()).sum::<usize>();
        if changed_rows > MAX_DIFF_ROWS || changed_bytes > MAX_DIFF_BYTES {
            capped = true;
            rows = Vec::new();
            continue;
        }
        for i in old_r {
            push(
                &mut rows,
                DiffRow {
                    op: DiffOp::Del,
                    old_line: Some(i as u32 + 1),
                    new_line: None,
                    text: a[i].to_string(),
                },
            );
        }
        for j in new_r {
            push(
                &mut rows,
                DiffRow {
                    op: DiffOp::Ins,
                    old_line: None,
                    new_line: Some(j as u32 + 1),
                    text: b[j].to_string(),
                },
            );
        }
    }
    if capped {
        return (s, None);
    }
    let hunks = group(rows);
    let (row_count, byte_count) = hunks
        .iter()
        .flatten()
        .fold((0usize, 0usize), |(r, b), row| (r + 1, b + row.text.len()));
    if row_count > MAX_DIFF_ROWS || byte_count > MAX_DIFF_BYTES {
        return (s, None);
    }
    (s, Some(hunks))
}

fn group(rows: Vec<DiffRow>) -> Vec<Vec<DiffRow>> {
    let n = rows.len();
    let mut keep = vec![false; n];
    for (i, r) in rows.iter().enumerate() {
        if r.op != DiffOp::Eq {
            let lo = i.saturating_sub(CONTEXT_LINES);
            let hi = (i + CONTEXT_LINES).min(n.saturating_sub(1));
            keep[lo..=hi].iter_mut().for_each(|k| *k = true);
        }
    }
    let mut out: Vec<Vec<DiffRow>> = Vec::new();
    let mut prev_kept = false;
    for (row, kept) in rows.into_iter().zip(keep) {
        if kept {
            if !prev_kept {
                out.push(Vec::new());
            }
            if let Some(h) = out.last_mut() {
                h.push(row);
            }
        }
        prev_kept = kept;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_count_changed_lines() {
        let s = stats("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(
            s,
            DiffStats {
                added: 2,
                removed: 1
            }
        );
        assert_eq!(s.summary(), "+2 \u{2212}1");
        assert_eq!(stats("same", "same"), DiffStats::default());
        assert_eq!(
            stats("", "x\ny"),
            DiffStats {
                added: 2,
                removed: 0
            }
        );
    }

    #[test]
    fn crlf_and_lf_lines_compare_equal() {
        assert_eq!(stats("a\r\nb", "a\nb"), DiffStats::default());
    }

    #[test]
    fn hunks_keep_context_and_split_far_changes() {
        let old: String = (1..=20).map(|i| format!("l{i}\n")).collect();
        let new = old.replace("l2\n", "L2\n").replace("l18\n", "L18\n");
        let (s, hunks) = hunks(&old, &new).unwrap();
        assert_eq!(
            s,
            DiffStats {
                added: 2,
                removed: 2
            }
        );
        assert_eq!(hunks.len(), 2);
        let first = &hunks[0];
        assert_eq!(first[0].old_line, Some(1));
        assert!(first.iter().any(|r| r.op == DiffOp::Del && r.text == "l2"));
        assert!(first.iter().any(|r| r.op == DiffOp::Ins && r.text == "L2"));
        // Changes at lines 2 and 18 are far apart: lines 9..11 are cut.
        assert!(hunks.iter().flatten().all(|r| r.old_line != Some(10)));
    }

    fn numbered(n: usize, suffix: &str) -> String {
        // No trailing newline: that would add one more (empty) unchanged row.
        (0..n)
            .map(|i| format!("{i}{suffix}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn output_row_cap_degrades_to_counts_at_the_boundary() {
        // Every line changes, so every row is kept: rows = removed + added.
        let at_cap = hunks(
            &numbered(MAX_DIFF_ROWS / 2, ""),
            &numbered(MAX_DIFF_ROWS / 2, "x"),
        );
        let (at_stats, rows) = at_cap.expect("exactly the cap still renders");
        assert_eq!(rows.iter().map(Vec::len).sum::<usize>(), MAX_DIFF_ROWS);
        assert_eq!(at_stats.added, (MAX_DIFF_ROWS / 2) as u64);

        let over = numbered(MAX_DIFF_ROWS / 2 + 1, "");
        let over_new = numbered(MAX_DIFF_ROWS / 2 + 1, "x");
        assert!(hunks(&over, &over_new).is_none());
        // Counts stay exact past the output cap (input is under MAX_DIFF_LINES).
        let s = stats(&over, &over_new);
        assert_eq!(s.added, (MAX_DIFF_ROWS / 2 + 1) as u64);
        assert_eq!(s.removed, (MAX_DIFF_ROWS / 2 + 1) as u64);
    }

    #[test]
    fn output_byte_cap_stops_one_huge_line() {
        // Two lines, far under the row cap, but one side is a single huge line.
        let big = "a".repeat(MAX_DIFF_BYTES);
        assert!(hunks(&big, "b").is_none());
        assert_eq!(
            stats(&big, "b"),
            DiffStats {
                added: 1,
                removed: 1
            }
        );
        // Just under the cap (old + new text together) still renders.
        let fits = "a".repeat(MAX_DIFF_BYTES - 1);
        assert!(hunks(&fits, "b").is_some());
        assert!(hunks(&fits, "bb").is_none());
    }

    #[test]
    fn a_capped_diff_is_one_pass_with_exact_counts_and_stops_building_rows() {
        // 15,000 changed lines a side: under the input cap, far over the row cap.
        let n = 15_000;
        let (old, new) = (numbered(n, ""), numbered(n, "x"));
        ROWS_BUILT.with(|c| c.set(0));
        let (stats, rows) = render(&old, &new);
        assert!(rows.is_none());
        assert_eq!(
            stats,
            DiffStats {
                added: n as u64,
                removed: n as u64
            }
        );
        // The counts match the standalone count.
        assert_eq!(stats, super::stats(&old, &new));
        // Rows were built only until the cap was passed (one op here), and
        // none for the rest.
        let built = ROWS_BUILT.with(|c| c.get());
        assert!(built <= 2 * n, "built {built}");
        // Many small ops: the build stops once the cap is passed.
        let old: String = (0..9_000).map(|i| format!("{i}\nkeep{i}\n")).collect();
        let new: String = (0..9_000).map(|i| format!("{i}x\nkeep{i}\n")).collect();
        ROWS_BUILT.with(|c| c.set(0));
        let (stats, rows) = render(&old, &new);
        assert!(rows.is_none());
        assert_eq!(stats.added, 9_000);
        let built = ROWS_BUILT.with(|c| c.get());
        assert!(built < 3 * MAX_DIFF_ROWS, "built {built} rows past the cap");
    }

    #[test]
    fn oversized_input_degrades_to_counts() {
        let old: String = (0..MAX_DIFF_LINES).map(|i| format!("{i}\n")).collect();
        let new = format!("{old}extra\n");
        assert!(hunks(&old, &new).is_none());
        assert_eq!(
            stats(&old, &new),
            DiffStats {
                added: 1,
                removed: 0
            }
        );
    }
}
