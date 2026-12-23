//! The Lead panel's decisions: every one the overview has, newest first and
//! in full, in a list that scrolls by itself.
//!
//! A long-running factory has up to 200 of them. A frame lays out the rows
//! in view; the others keep the height they were measured at.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use claudette::model::EventLine;
use claudette::model::factory_overview::{DecisionItem, FactoryOverview};
use egui::{Galley, Id, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::model;
use crate::i18n::{tf, word};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};

/// The list's height before it scrolls.
const MAX_HEIGHT: f32 = 300.0;
const PAD_X: f32 = 16.0;
const PAD_Y: f32 = 8.0;
const GAP: f32 = 8.0;
const SEQ_WIDTH: f32 = 44.0;
const LINE: f32 = 16.0;
/// Between a decision and its reason.
const REASON_GAP: f32 = 4.0;
/// A row that has not been measured: one line.
const ESTIMATE: f32 = LINE + 2.0 * PAD_Y;
/// Rows out of view that a frame may measure.
const MEASURED_AHEAD: usize = 16;
/// What an arrow key scrolls.
const STEP: f32 = 40.0;

/// The overview's decisions. One from before it had them leaves the
/// snapshot's few, with their text cut short.
pub fn newest_first<'a>(
    overview: &'a FactoryOverview,
    recent: &[EventLine],
) -> Cow<'a, [DecisionItem]> {
    if !overview.decisions.is_empty() {
        return Cow::Borrowed(&overview.decisions);
    }
    let mut out: Vec<_> = recent
        .iter()
        .map(|d| DecisionItem {
            event_id: d.event_id,
            seq: d.seq,
            task_id: d.task_id.clone(),
            text: d.summary.clone(),
            reason: None,
            created_at: d.created_at.clone(),
        })
        .collect();
    out.sort_by_key(|d| std::cmp::Reverse(d.seq.unwrap_or(d.event_id)));
    Cow::Owned(out)
}

/// What a frame leaves for the next one.
#[derive(Clone, Default)]
struct Memory {
    /// Width, zoom and language the heights belong to.
    measure: Option<(i32, i32, &'static str)>,
    generation: u32,
    /// Row heights by event, and the generation each was measured in.
    heights: HashMap<i64, (f32, u32)>,
    offset: f32,
    view: f32,
    /// The decision at the top of a scrolled list, and how much of it is
    /// above the view.
    anchor: Option<(i64, f32)>,
    #[cfg(test)]
    laid_out: usize,
}

/// What laying out a row takes.
struct Lay<'a> {
    ui: &'a Ui,
    t: &'a ThemeTokens,
    width: f32,
    now: chrono::DateTime<chrono::Utc>,
}

impl Memory {
    /// Lay a row out and note its height.
    fn row(&mut self, lay: &Lay, d: &DecisionItem) -> Row {
        let row = Row::new(lay.ui, lay.t, d, lay.width, lay.now);
        let known = (row.height(), self.generation);
        self.heights.insert(d.event_id, known);
        #[cfg(test)]
        {
            self.laid_out += 1;
        }
        row
    }

    /// Measure up to `most` rows that need it. Whether more do.
    fn measure(&mut self, lay: &Lay, list: &[DecisionItem], most: usize) -> bool {
        let mut left = most;
        for d in list {
            if !height(self, d).1 {
                if left == 0 {
                    return true;
                }
                left -= 1;
                self.row(lay, d);
            }
        }
        false
    }

    /// Measure the rows the view will show from the anchor down.
    fn measure_view(&mut self, lay: &Lay, list: &[DecisionItem]) {
        let Some((event, into)) = self.anchor else {
            return;
        };
        let mut below = -into;
        for d in list.iter().skip_while(|d| d.event_id != event) {
            if below >= self.view {
                break;
            }
            if !height(self, d).1 {
                self.row(lay, d);
            }
            below += height(self, d).0;
        }
    }

    /// The offset that keeps the anchor where it was, if that has changed.
    fn moved(&self, list: &[DecisionItem]) -> Option<f32> {
        let (event, into) = self.anchor?;
        let at = list.iter().position(|d| d.event_id == event)?;
        let top: f32 = list[..at].iter().map(|d| height(self, d).0).sum();
        let to = top + into.min(height(self, &list[at]).0);
        let to = to.min(self.end(list));
        ((to - self.offset).abs() > 0.1).then_some(to)
    }

    /// The furthest the list scrolls.
    fn end(&self, list: &[DecisionItem]) -> f32 {
        let total: f32 = list.iter().map(|d| height(self, d).0).sum();
        (total - self.view).max(0.0)
    }

    /// Note what is at the top. A list at its very top stays there.
    fn set_anchor(&mut self, list: &[DecisionItem]) {
        self.anchor = None;
        if self.offset < 0.5 {
            return;
        }
        let mut y = 0.0;
        for d in list {
            let h = height(self, d).0;
            if y + h > self.offset {
                self.anchor = Some((d.event_id, self.offset - y));
                return;
            }
            y += h;
        }
    }
}

/// A row's texts, laid out.
struct Row {
    seq: Arc<Galley>,
    text: Arc<Galley>,
    reason: Option<Arc<Galley>>,
    age: Arc<Galley>,
}

impl Row {
    fn new(
        ui: &Ui,
        t: &ThemeTokens,
        d: &DecisionItem,
        width: f32,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        let lay = |s: String, font, color, max: f32| {
            let mut job = egui::text::LayoutJob::simple(s, font, color, max);
            job.sections[0].format.line_height = Some(LINE);
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let size = Type::Caption.size();
        let code = || mono(size, Weight::Regular);
        let seq = d
            .seq
            .map(|n| tf("factoryOverview", "lead.decision_no", &[("seq", &n)]))
            .unwrap_or_default();
        let seq = lay(seq, code(), t.c.text_muted, f32::INFINITY);
        let age = model::seconds_since(&d.created_at, now)
            .map(model::age)
            .unwrap_or_default();
        let age = lay(age, code(), t.c.text_dim, f32::INFINITY);
        let body = width - 2.0 * (PAD_X + GAP) - seq.size().x.max(SEQ_WIDTH) - age.size().x;
        let body = body.max(1.0);
        let font = || sans(size, Weight::Regular);
        let text = lay(d.text.clone(), font(), t.c.text_muted, body);
        let reason = d.reason.as_ref().map(|r| {
            let line = tf("factoryOverview", "lead.decision_reason", &[("reason", r)]);
            lay(line, font(), t.c.text_dim, body)
        });
        Self {
            seq,
            text,
            reason,
            age,
        }
    }

    fn height(&self) -> f32 {
        let reason = self
            .reason
            .as_ref()
            .map_or(0.0, |r| REASON_GAP + r.size().y);
        2.0 * PAD_Y + (self.text.size().y + reason).max(LINE)
    }

    fn draw(self, ui: &mut Ui, rect: Rect, event: i64) {
        let mut put = |name: &str, at: egui::Pos2, g: Arc<Galley>| {
            let place = egui::UiBuilder::new()
                .id_salt((event, name))
                .max_rect(Rect::from_min_size(at, g.size()));
            let below = at.y + g.size().y;
            ui.scope_builder(place, |ui| ui.add(egui::Label::new(g)));
            below
        };
        let top = rect.top() + PAD_Y;
        let x = rect.left() + PAD_X + self.seq.size().x.max(SEQ_WIDTH) + GAP;
        let age = rect.right() - PAD_X - self.age.size().x;
        put("seq", pos2(rect.left() + PAD_X, top), self.seq);
        let below = put("text", pos2(x, top), self.text);
        if let Some(reason) = self.reason {
            put("reason", pos2(x, below + REASON_GAP), reason);
        }
        put("age", pos2(age, top), self.age);
    }
}

/// Where the keys send a focused list, given its last offset and height.
fn key_scroll(ui: &Ui, id: Id, m: &Memory) -> Option<f32> {
    if !ui.memory(|mem| mem.has_focus(id)) {
        return None;
    }
    ui.memory_mut(|mem| {
        let filter = egui::EventFilter {
            vertical_arrows: true,
            ..Default::default()
        };
        mem.set_focus_lock_filter(id, filter);
    });
    let page = (m.view - STEP).max(STEP);
    ui.input_mut(|i| {
        let mut hit = |mods, key| i.consume_key(mods, key);
        let none = Modifiers::NONE;
        if hit(none, Key::ArrowDown) {
            Some(m.offset + STEP)
        } else if hit(none, Key::ArrowUp) {
            Some(m.offset - STEP)
        } else if hit(Modifiers::SHIFT, Key::Space) || hit(none, Key::PageUp) {
            Some(m.offset - page)
        } else if hit(none, Key::Space) || hit(none, Key::PageDown) {
            Some(m.offset + page)
        } else if hit(none, Key::Home) {
            Some(0.0)
        } else if hit(none, Key::End) {
            Some(f32::MAX)
        } else {
            None
        }
    })
}

pub fn show(ui: &mut Ui, t: &ThemeTokens, factory_id: &str, list: &[DecisionItem]) {
    let id = Id::unique(("lead-decisions", factory_id));
    let mut m: Memory = ui.data_mut(|d| std::mem::take(d.get_temp_mut_or_default(id)));
    let width = ui.available_width();
    let measure = (
        (width * 2.0).round() as i32,
        (ui.ctx().pixels_per_point() * 100.0).round() as i32,
        crate::i18n::language(),
    );
    if m.measure != Some(measure) {
        m.measure = Some(measure);
        m.generation = m.generation.wrapping_add(1);
    }
    if m.heights.len() > 2 * list.len() {
        m.heights.clear();
    }

    let mut area = egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(MAX_HEIGHT)
        .min_scrolled_height(MAX_HEIGHT)
        .auto_shrink([false, true]);
    let now = chrono::Utc::now();
    let lay = Lay { ui, t, width, now };
    m.measure_view(&lay, list);
    let mut more = m.measure(&lay, list, MEASURED_AHEAD);
    // New decisions and other heights leave the reader's place alone.
    let mut to = m.moved(list);
    m.offset = to.unwrap_or(m.offset);
    if let Some(key) = key_scroll(ui, id, &m) {
        if key == f32::MAX {
            more = m.measure(&lay, list, usize::MAX);
        }
        to = Some(key.clamp(0.0, m.end(list)));
    }
    let kinetic = ui.spacing().scroll.kinetic;
    if let Some(to) = to {
        area = area.vertical_scroll_offset(to);
        // egui springs back from what was past the end a frame ago.
        ui.spacing_mut().scroll.kinetic.rubber_band = false;
    }
    let out = area.show_viewport(ui, |ui, view| {
        let origin = ui.max_rect().min;
        let mut y = 0.0;
        for (i, d) in list.iter().enumerate() {
            let mut h = height(&m, d).0;
            if y < view.max.y && y + h > view.min.y {
                let row = m.row(&Lay { ui, t, width, now }, d);
                h = row.height();
                let rect = Rect::from_min_size(origin + vec2(0.0, y), vec2(width, h));
                if i > 0 {
                    let line = Stroke::new(1.0, t.c.border_subtle);
                    ui.painter().hline(rect.x_range(), rect.top() + 0.5, line);
                }
                row.draw(ui, rect, d.event_id);
            }
            y += h;
        }
        ui.allocate_rect(Rect::from_min_size(origin, vec2(width, y)), Sense::hover());
        if more {
            // More to measure, so the scrollbar settles on its own.
            ui.ctx().request_repaint();
        }
    });
    ui.spacing_mut().scroll.kinetic = kinetic;
    m.offset = out.state.clamped_offset().y;
    m.view = out.inner_rect.height();
    m.set_anchor(list);

    let list = ui.interact(out.inner_rect, id, Sense::focusable_noninteractive());
    list.widget_info(|| {
        let name = word!("factoryOverview", "lead.decisions_aria");
        egui::WidgetInfo::labeled(egui::Role::List, true, name)
    });
    if list.has_focus() && crate::ui::focus_ring::visible(ui.ctx()) {
        // Inside the edge, where the panel does not clip it.
        crate::ui::focus_ring::drawn(ui.ctx(), list.rect);
        let ring = Stroke::new(2.0, t.c.focus_ring);
        ui.painter()
            .rect_stroke(list.rect, 0.0, ring, StrokeKind::Inside);
    }
    if list.contains_pointer() && ui.input(|i| i.pointer.primary_pressed()) {
        list.request_focus();
    }
    ui.data_mut(|d| d.insert_temp(id, m));
}

/// A row's last known height, and whether it still holds.
fn height(m: &Memory, d: &DecisionItem) -> (f32, bool) {
    m.heights
        .get(&d.event_id)
        .map_or((ESTIMATE, false), |(h, at)| (*h, *at == m.generation))
}

#[cfg(test)]
mod tests;
