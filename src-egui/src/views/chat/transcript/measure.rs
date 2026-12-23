//! When rows get their heights.
//!
//! What is on screen, and a little around it, is measured in the frame that
//! needs it. The rest follows a few milliseconds per frame, nearest first,
//! so a long chat opens as fast as a short one and a scroll never meets a
//! row without a height. Until then a row counts with a guess from its text,
//! close enough that the scroll bar hardly moves.

use std::ops::Range;
use std::time::{Duration, Instant};

use claudette::model::ChatRole;
use egui::{Rect, Ui, UiBuilder, pos2, vec2};

use super::layout::{ESTIMATE, Layout, Row, RowKind};
use super::{OVERSCAN, ROW_MAX_H, RowCx, draw_row, find, row_blocks, row_id, snap};
use crate::ui::markdown::Block;

/// Per-frame time spent on rows away from the view, and on rows whose height
/// is from an older width or zoom (they keep it as an estimate).
const BUDGET: Duration = Duration::from_millis(4);
/// Rows this far from the viewport are measured in the frame they arrive.
const AHEAD: f32 = 1200.0;

/// Measure a row off screen without painting or registering hit targets.
pub(super) fn measure_row(
    ui: &mut Ui,
    rc: &RowCx,
    row: Row,
    blocks: Option<&[Block]>,
    x: f32,
    w: f32,
    find: &find::Index,
) -> (f32, crate::ui::text_search::Hits) {
    let top = snap(ui.max_rect().top(), ui.ctx().pixels_per_point());
    let rect = Rect::from_min_size(pos2(x, top), vec2(w, ROW_MAX_H));
    let mut child = ui.new_child(
        UiBuilder::new()
            .scope_id(row_id(rc.cs, row.key))
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .invisible(),
    );
    child.set_clip_rect(Rect::NOTHING);
    let mut ignored = None;
    let (_, mut hits) = find.draw(row, rc.t, || {
        draw_row(&mut child, rc, row, blocks, &mut ignored)
    });
    hits.active_y = hits.active_y.map(|y| y - top);
    (child.min_rect().height(), hits)
}

/// Measure the rows near the view, and further ones within [`BUDGET`]. Rows
/// in `skip` are about to be drawn, which measures them: a stale one there
/// waits for that. True if any row is left for a later frame.
pub(super) fn measure_pending(
    ui: &mut Ui,
    lay: &mut Layout,
    rc: &RowCx,
    x: f32,
    w: f32,
    view_h: f32,
    skip: Range<usize>,
) -> bool {
    if lay.unmeasured().next().is_none() {
        return false;
    }
    let started = Instant::now();
    let n = lay.rows.len();
    // Rows from here on start at or below the top of the view; at the end of
    // the chat all of them are above the bottom of it.
    let (at, down, up) = match lay.anchor.and_then(|a| lay.index_of(a.key)) {
        Some(i) if !lay.at_bottom => (i, view_h + AHEAD, AHEAD),
        _ => (n, 0., view_h + OVERSCAN),
    };
    let mut far = (n, 0);
    let mut stale = Vec::new();
    let mut left = false;
    let mut walk = |lay: &mut Layout, rows: &mut dyn Iterator<Item = usize>, reach: f32| {
        let mut y = 0.;
        for i in rows {
            let row = lay.rows[i];
            // The tail and the prompts are measured whenever they are drawn:
            // the prompts hold editors and buttons, never to be drawn twice.
            let drawn = matches!(row.kind, RowKind::Tail | RowKind::Prompts);
            match lay.height(row.key) {
                None if drawn => {}
                None if y > reach => return Some(i),
                None => measure(ui, lay, rc, row, x, w),
                Some((_, false)) if !drawn => stale.push(i),
                Some(_) => {}
            }
            y += lay.row_height(row.key);
        }
        None
    };
    if let Some(i) = walk(lay, &mut (at..n), down) {
        far.0 = i;
    }
    if let Some(i) = walk(lay, &mut (0..at).rev(), up) {
        far.1 = i + 1;
    }
    // Not in a frame that opens the chat or shows what a click did: that one
    // is waited for. Nor while the width changes, as when a sidebar slides:
    // the next frame would do it all again.
    if lay.last_top.is_none() || lay.resizing || ui.ctx().current_pass_index() > 0 {
        return true;
    }
    // Nor while the scroll bar may be held: its place in a chat whose length
    // changes is another place. Letting go wakes the window again.
    if ui.input(|i| i.pointer.primary_down()) {
        return false;
    }
    // Upwards first: that is where a chat is read from its end.
    let rest = (0..far.1).rev().chain(far.0..n);
    for i in stale.into_iter().chain(rest) {
        let row = lay.rows[i];
        if matches!(row.kind, RowKind::Tail | RowKind::Prompts)
            || lay.height(row.key).is_some_and(|(_, fresh)| fresh)
        {
            continue;
        }
        if skip.contains(&i) && lay.height(row.key).is_some() {
            continue;
        }
        if started.elapsed() > BUDGET {
            left = true;
            break;
        }
        measure(ui, lay, rc, row, x, w);
    }
    left
}

fn measure(ui: &mut Ui, lay: &mut Layout, rc: &RowCx, row: Row, x: f32, w: f32) {
    let blocks = row_blocks(lay, rc, row);
    let blocks = blocks.as_deref().map(Vec::as_slice);
    let (h, hits) = measure_row(ui, rc, row, blocks, x, w, &lay.find);
    lay.find.record(row, hits);
    lay.record(row.key, h);
}

/// A height for every row that has none yet, from the length of its text.
pub(super) fn guess_heights(lay: &mut Layout, rc: &RowCx, w: f32) {
    for i in 0..lay.rows.len() {
        let row = lay.rows[i];
        if lay.height(row.key).is_some() {
            continue;
        }
        let msg = match row.kind {
            RowKind::Message { msg, .. } => msg,
            // Nothing, most of the time.
            RowKind::Tail | RowKind::Prompts => {
                lay.guess(row.key, 0.);
                continue;
            }
            _ => continue,
        };
        let Some(m) = rc.transcript.messages.get(msg) else {
            continue;
        };
        let h = match m.role {
            ChatRole::Assistant => reply_height(&m.content, w),
            ChatRole::User => 62. + LINE * wrapped(&m.content, w - 28.),
            ChatRole::System => ESTIMATE,
        };
        // Whole points, as egui rounds offsets: the view must not drift.
        lay.guess(row.key, h.round());
    }
    lay.rebuild_tops();
}

/// Body text: 13px at 1.55.
const LINE: f32 = 13. * 1.55;
/// The mean advance of a 13px letter.
const LETTER: f32 = 6.6;

fn wrapped(text: &str, w: f32) -> f32 {
    let per_line = (w / LETTER).max(1.);
    text.lines()
        .map(|l| (l.len() as f32 / per_line).ceil().max(1.))
        .sum()
}

/// Fences keep their lines; anything else wraps, with a gap per block.
fn reply_height(text: &str, w: f32) -> f32 {
    let (mut h, mut fenced) = (40., false);
    for line in text.lines() {
        if line.starts_with("```") {
            fenced = !fenced;
            h += 26.;
        } else if fenced {
            h += 17.;
        } else if line.is_empty() {
            h += 6.;
        } else {
            h += 2. + LINE * wrapped(line, w);
        }
    }
    h
}
