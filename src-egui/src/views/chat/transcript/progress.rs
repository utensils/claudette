//! How far the task list is, under a finished turn
//! and under the live one.
use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use std::hash::{Hash, Hasher};

use super::{Row, RowCx, RowKind, hash_of};
use crate::chat_state::tasks::{Call, Progress, derive_tasks, has_task_activity};
use crate::state::{LiveSegment, LiveTurn, ToolCall};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};

/// Rows are keyed by what they show, so one that gains a bar is measured
/// again.
pub(super) fn key_rows(rows: &mut [Row], progress: &[Option<Progress>]) {
    for row in rows {
        if let RowKind::Message { tools: Some(j), .. } = row.kind
            && let Some(Some(p)) = progress.get(j)
        {
            row.key = hash_of((row.key, p.done, p.total));
        }
    }
}

pub(super) fn bar(ui: &mut Ui, t: &ThemeTokens, p: Progress) {
    if p.total == 0 {
        return;
    }
    let c = &t.c;
    let args: [(&str, &dyn std::fmt::Display); 2] = [("completed", &p.done), ("total", &p.total)];
    let text = crate::i18n::tf("chat", "task_progress_count", &args);
    let font = sans(11., Weight::Regular);
    let g = ui.painter().layout_no_wrap(text.clone(), font, c.text_dim);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 25.), Sense::hover());
    let cy = r.center().y;
    let left = r.right() - 10. - g.size().x;
    let track = Rect::from_min_max(pos2(r.left() + 10., cy - 2.), pos2(left - 8., cy + 2.));
    if track.width() > 0. {
        let mut fill = track;
        fill.set_width(track.width() * p.done as f32 / p.total as f32);
        let color = if p.done == p.total {
            c.badge_done
        } else {
            c.accent_dim
        };
        ui.painter().rect_filled(track, 2., c.divider);
        ui.painter().rect_filled(fill, 2., color);
    }
    let at = pos2(left, cy - g.size().y / 2.);
    ui.painter().galley(at, g, c.text_dim);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
}

/// Only while the turn itself has touched the list; counts everything
/// before it too. Read again when a call arrives, grows or returns.
pub(super) fn live(ui: &mut Ui, rc: &RowCx, live: &LiveTurn) {
    let calls = || {
        live.segments.iter().filter_map(|s| match s {
            LiveSegment::Tool(tool) => Some(tool),
            _ => None,
        })
    };
    if !has_task_activity(calls().map(|c: &ToolCall| c.name.as_str())) {
        return;
    }
    let turns = &rc.transcript.turns;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    turns.len().hash(&mut h);
    turns.first().map(|t| &t.checkpoint_id).hash(&mut h);
    turns.last().map(|t| &t.checkpoint_id).hash(&mut h);
    for c in calls() {
        (&c.id, c.input.len(), c.result.is_some()).hash(&mut h);
    }
    let sig = h.finish();
    let id = Id::unique(("live-task-progress", rc.cs));
    let known = ui.data(|d| d.get_temp::<(u64, Progress)>(id));
    let progress = match known.filter(|(at, _)| *at == sig) {
        Some((_, progress)) => progress,
        None => {
            let live = calls().map(|c| Call::live(c, None));
            let list = derive_tasks(turns.iter().flat_map(Call::saved).chain(live));
            let progress = Progress {
                done: list.done(),
                total: list.tasks.len(),
            };
            ui.data_mut(|d| d.insert_temp(id, (sig, progress)));
            progress
        }
    };
    bar(ui, rc.t, progress);
}
