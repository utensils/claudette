//! The by-worker layout's extras: sketches of what starts
//! next, the outline of a silent run and the busy-slots strip.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use egui::{Rect, Sense, Ui, pos2};

use claudette::model::factory_overview::{Lane, NextItem, WaitsOn};
use claudette::model::{FactoryRun, StallCause};

use super::{NS, end, start};
use crate::i18n::tf;
use crate::theme::ThemeTokens;

const BUCKETS: usize = 24;

/// Runs a lane reports as running without output.
pub fn silent(lanes: &[Lane]) -> HashSet<&str> {
    lanes
        .iter()
        .filter_map(|l| l.run.as_ref())
        .filter(|r| {
            r.stall
                .as_ref()
                .is_some_and(|s| s.cause == StallCause::RunSilent)
        })
        .map(|r| r.run_id.as_str())
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sketch<'a> {
    pub title: &'a str,
    pub end: DateTime<Utc>,
}

/// The first ready tasks, in the slots that free first (idle now, then the
/// longest running), each the width of a median finished run.
pub fn up_next<'a>(
    slots: &[Vec<&FactoryRun>],
    queue: &'a [NextItem],
    now: DateTime<Utc>,
) -> Vec<Option<Sketch<'a>>> {
    let mut finished: Vec<i64> = slots
        .iter()
        .flatten()
        .filter(|r| r.finished_at.is_some())
        .filter_map(|r| Some((end(r, now) - start(r)?).num_seconds()))
        .collect();
    finished.sort_unstable();
    let typical = finished
        .get(finished.len() / 2)
        .copied()
        .unwrap_or(30 * 60)
        .max(60);
    let mut order: Vec<usize> = (0..slots.len()).collect();
    order.sort_by_key(|&i| {
        let live = slots[i].iter().find(|r| r.finished_at.is_none());
        (live.is_some(), live.and_then(|r| start(r)), i)
    });
    let ready = queue
        .iter()
        .filter(|n| matches!(n.waits_on, WaitsOn::Ready { .. }));
    let mut out = vec![None; slots.len()];
    for (slot, item) in order.into_iter().zip(ready) {
        out[slot] = Some(Sketch {
            title: &item.title,
            end: now + Duration::seconds(typical),
        });
    }
    out
}

/// Per time bucket up to now, how many slots have a run in it.
pub fn busy_buckets(
    slots: &[Vec<&FactoryRun>],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) -> [usize; BUCKETS] {
    let width = (to - from) / BUCKETS as i32;
    std::array::from_fn(|i| {
        let a = from + width * i as i32;
        let b = a + width;
        if a >= now {
            return 0;
        }
        slots
            .iter()
            .filter(|runs| {
                runs.iter()
                    .any(|r| start(r).is_some_and(|s| s < b && end(r, now) > a))
            })
            .count()
    })
}

/// The strip's bars, filling `track`.
pub fn busy_strip(
    ui: &mut Ui,
    t: &ThemeTokens,
    slots: &[Vec<&FactoryRun>],
    track: Rect,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) {
    let width = track.width() / BUCKETS as f32;
    let max = slots.len().max(1) as f32;
    for (i, count) in busy_buckets(slots, from, to, now).into_iter().enumerate() {
        let x = track.left() + width * i as f32;
        let column = Rect::from_min_max(
            pos2(x + 1.0, track.top()),
            pos2(x + width - 1.0, track.bottom()),
        );
        let mut bar = column;
        bar.set_top(column.bottom() - column.height() * count as f32 / max);
        ui.painter()
            .rect_filled(bar, 0, t.c.text_dim.gamma_multiply(0.7));
        ui.interact(column, ui.scope_id().with(("busy", i)), Sense::hover())
            .on_hover_text(tf(NS, "tracks.busy_bucket", &[("count", &count)]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(start: &str, finish: Option<&str>) -> FactoryRun {
        serde_json::from_value(serde_json::json!({
            "id": "r", "factory_id": "f", "task_id": "t", "role": "r",
            "role_kind": "implement", "status": "running",
            "started_at": start, "finished_at": finish, "created_at": start,
        }))
        .unwrap()
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn sketches_fill_idle_slots_first_and_buckets_count_busy_ones() {
        let now = at("2026-12-01T12:00:00Z");
        let live = run("2026-12-01T11:00:00Z", None);
        let done = run("2026-12-01T10:00:00Z", Some("2026-12-01T10:20:00Z"));
        let slots = [vec![&live], vec![&done]];
        let queue: Vec<NextItem> = serde_json::from_value(serde_json::json!([
            { "task_id": "a", "title": "A", "stage": "backlog", "risk": "routine",
              "waits_on": { "kind": "slot" } },
            { "task_id": "b", "title": "B", "stage": "backlog", "risk": "routine",
              "waits_on": { "kind": "ready", "position": 1 } },
        ]))
        .unwrap();
        let out = up_next(&slots, &queue, now);
        assert_eq!(out[0], None);
        let b = out[1].as_ref().unwrap();
        // Run times are read to the second.
        assert_eq!(b.title, "B");
        assert!((b.end - at("2026-12-01T12:20:00Z")).num_seconds().abs() <= 1);
        let busy = busy_buckets(&slots, at("2026-12-01T10:00:00Z"), now, now);
        assert_eq!((busy[0], busy[5], busy[23]), (1, 0, 1));
    }
}
