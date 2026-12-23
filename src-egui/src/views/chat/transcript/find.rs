//! Find occurrences in rendered text, including rows outside the viewport.
//! A row's regular measuring pass and its search pass use the same renderer.
//! Index a bounded slice per frame, keeping only counts and fold overrides.
use super::{Layout, Row, RowCx, RowKind, measure_row, row_blocks};
use crate::chat_state::find::Find;
use crate::ui::text_search::{self, Hits, Needle};
use egui::Ui;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Index {
    query: String,
    needle: Option<Arc<Needle>>,
    rows: HashMap<u64, Hits>,
    selected: Option<(u64, usize)>,
    positioned: Option<(u64, usize)>,
    tail_signature: Option<u64>,
}

#[derive(Default)]
pub(super) struct Result {
    pub count: usize,
    pending: bool,
    pub scroll_to: Option<f32>,
}

impl Index {
    pub fn draw<R>(
        &self,
        row: Row,
        t: &crate::theme::ThemeTokens,
        f: impl FnOnce() -> R,
    ) -> (R, Hits) {
        let active = self
            .selected
            .filter(|(key, _)| *key == row.key)
            .map(|(_, i)| i);
        match &self.needle {
            Some(q) => text_search::with_row(q, active, t, f),
            None => (f(), Hits::default()),
        }
    }
    pub fn retain(&mut self, keys: &std::collections::HashSet<u64>) {
        self.rows.retain(|k, _| keys.contains(k));
    }
    pub fn record(&mut self, row: Row, hits: Hits) {
        if self.needle.is_some() {
            self.rows.insert(row.key, hits);
        }
    }
    fn reset(&mut self, query: &str) -> Vec<u64> {
        if self.query == query {
            return vec![];
        }
        let changed = self
            .rows
            .drain()
            .filter_map(|(k, h)| h.expanded.then_some(k))
            .collect();
        self.query = query.to_owned();
        self.needle = (!query.is_empty()).then(|| Arc::new(Needle::new(query)));
        self.positioned = None;
        self.selected = None;
        changed
    }
    /// Stream edits replace or append the last segment. Completed rows
    /// already include content and tool identity in the layout key.
    fn update_tail(&mut self, rc: &RowCx) {
        use crate::state::LiveSegment;
        let signature = rc.live.map(|live| {
            super::hash_of((
                live.segments.len(),
                live.segments.last().map(|s| match s {
                    LiveSegment::Text(text)
                    | LiveSegment::Note(text)
                    | LiveSegment::Thinking(text)
                    | LiveSegment::Steering { text, .. } => text.len(),
                    LiveSegment::Tool(tool) => {
                        tool.input.len() + tool.result.as_ref().map_or(0, String::len)
                    }
                }),
            ))
        });
        if self.tail_signature != signature {
            self.rows.remove(&super::TAIL_KEY);
            self.tail_signature = signature;
        }
    }
}

pub(super) fn begin(lay: &mut Layout, find: Option<&Find>) {
    if find.is_none() && lay.find.query.is_empty() {
        return;
    }
    let query = find.filter(|s| s.open).map_or("", |f| f.query.as_str());
    for key in lay.find.reset(query) {
        lay.invalidate_height(key);
    }
}

/// Reuse row counts until a message or the query changes. Re-measure
/// only the target to locate a particular occurrence in a tall row.
pub(super) fn prepare(
    ui: &mut Ui,
    lay: &mut Layout,
    rc: &RowCx,
    x: f32,
    w: f32,
    find: Option<&Find>,
) -> Result {
    let Some(find) = find.filter(|f| f.open && !f.query.is_empty()) else {
        return Result::default();
    };
    lay.find.update_tail(rc);
    let started = Instant::now();
    let mut count = 0;
    let mut first = None;
    let mut chosen = None;
    let mut pending = false;
    for i in 0..lay.rows.len() {
        let row = lay.rows[i];
        if !matches!(
            row.kind,
            RowKind::Message { .. } | RowKind::Local(_) | RowKind::Tail
        ) {
            continue;
        }
        if !lay.find.rows.contains_key(&row.key) {
            if started.elapsed() > Duration::from_millis(5) {
                pending = true;
                break;
            }
            let blocks = row_blocks(lay, rc, row);
            let (height, hits) = measure_row(
                ui,
                rc,
                row,
                blocks.as_deref().map(Vec::as_slice),
                x,
                w,
                &lay.find,
            );
            lay.find.record(row, hits);
            lay.record(row.key, height);
        }
        let n = lay.find.rows[&row.key].count;
        if n > 0 {
            first.get_or_insert((i, 0));
            if (count..count + n).contains(&find.index) {
                chosen = Some((i, find.index - count));
            }
            count += n;
        }
    }
    if pending {
        ui.ctx().request_repaint();
    }
    let mut result = Result {
        count,
        pending,
        scroll_to: None,
    };
    // Keep an existing selection while indexing earlier rows on reopen.
    let Some((i, ordinal)) = chosen.or(if pending { None } else { first }) else {
        lay.find.selected = None;
        lay.find.positioned = None;
        return result;
    };
    let row = lay.rows[i];
    let target = Some((row.key, ordinal));
    lay.find.selected = target;
    if !find.seek && lay.find.positioned == target {
        return result;
    }
    let blocks = row_blocks(lay, rc, row);
    let (height, hits) = measure_row(
        ui,
        rc,
        row,
        blocks.as_deref().map(Vec::as_slice),
        x,
        w,
        &lay.find,
    );
    lay.record(row.key, height);
    lay.find.record(row, hits);
    lay.rebuild_tops();
    if let Some(delta) = hits.active_y {
        let center = ui.available_height() * 0.5;
        result.scroll_to = Some((lay.tops[i] + delta - center + super::PAD_Y).max(0.));
        lay.find.positioned = target;
    }
    result
}

pub(super) fn update(ui: &Ui, find: &mut Find, result: Result) {
    if find.pending != result.pending || find.total != result.count {
        find.update_total(result.count, result.pending);
        ui.ctx().request_repaint();
    }
    if result.scroll_to.is_some() || find.query.is_empty() {
        find.seek = false;
    }
}
