//! The "N agents" header (`AgentRollupGroup`): a glyph per agent, how many
//! are in each state, their tokens, the longest time and Stop all.
use egui::{Id, Rect, Sense, Ui, Vec2, pos2, vec2};

use super::model::TaskState;
use crate::format::format_count;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{Button, paint_focus_ring, radius, truncated};

/// `MAX_GROUP_GLYPHS`.
const MAX_GLYPHS: usize = 8;

#[derive(Debug, Clone)]
pub struct Brief {
    pub state: TaskState,
    pub tokens: Option<i64>,
    pub elapsed: Option<i64>,
    pub task: Option<String>,
    /// Already asked to stop.
    pub busy: bool,
}

fn counts(briefs: &[Brief]) -> String {
    let each = TaskState::ALL.into_iter().filter_map(|state| {
        let n = briefs.iter().filter(|b| b.state == state).count();
        (n > 0).then(|| state.count(n))
    });
    each.collect::<Vec<_>>().join(" · ")
}

/// Whether the header was pressed, and the tasks to stop.
pub fn header(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    label: &str,
    expanded: bool,
    briefs: &[Brief],
) -> (bool, Vec<String>) {
    let c = &t.c;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 28.));
    let cy = rect.center().y;
    let mut hit = rect;
    let tasks: Vec<String> = briefs.iter().filter_map(|b| b.task.clone()).collect();
    let mut stop = Vec::new();
    if !tasks.is_empty() {
        let mut area = rect;
        area.max.x -= 12.;
        let count = tasks.len();
        let aria = tf("chat", "agents_stop_all_aria", &[("count", &count)]);
        let busy = briefs.iter().all(|b| b.task.is_none() || b.busy);
        let button = Button::new(tr("chat", "agents_stop_all")).enabled(!busy);
        let (left, clicked) = super::stop_button(ui, t, area, "all", button, &aria);
        hit.max.x = left - 8.;
        if clicked {
            stop = tasks;
        }
    }
    let resp = ui.interact(hit, id.with("header"), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(hit, radius(t.radii.lg - 1.), c.hover_bg_subtle);
    }
    if resp.has_focus() {
        paint_focus_ring(p, hit.shrink(3.), 4., t);
    }
    let mut x = hit.left() + 10.;
    let at = Rect::from_center_size(pos2(x + 5., cy), Vec2::splat(10.));
    icons::text_chevron(p, at, !expanded, c.text_faint);
    x += 16.;
    let side = GlyphSize::X1.side();
    for b in briefs.iter().take(MAX_GLYPHS) {
        let at = Rect::from_min_size(pos2(x, cy - side / 2.), Vec2::splat(side));
        agent_status::paint(ui, at, t, b.state.glyph(), GlyphSize::X1, true);
        x += side + 3.;
    }
    let put = |x: &mut f32, text: &str, font, color, room: f32| {
        if room < 12. {
            return;
        }
        let g = truncated(ui, text, font, color, room);
        let w = g.size().x;
        let at = pos2(*x, cy - g.size().y / 2.);
        ui.painter().galley(at, g, color);
        *x += w;
    };
    if let Some(more) = briefs.len().checked_sub(MAX_GLYPHS).filter(|n| *n > 0) {
        x += 2.;
        let font = mono(Type::Micro.size(), Weight::Regular);
        put(&mut x, &format!("+{more}"), font, c.text_muted, 40.);
    }
    x += 3.;
    let right = hit.right() - 10.;
    let font = sans(12., Weight::Medium);
    let room = right - x;
    put(&mut x, label, font, c.text_muted, room);
    x += 6.;

    // The figures give way before the counts do.
    let layout = |s: String, color| {
        let g = ui.painter().layout_no_wrap(s, Type::Meta.font(), color);
        (g, color)
    };
    let tokens = briefs.iter().filter_map(|b| b.tokens).reduce(|a, b| a + b);
    let longest = briefs.iter().filter_map(|b| b.elapsed).max();
    let counts = counts(briefs);
    let wanted = ui
        .painter()
        .layout_no_wrap(counts.clone(), Type::Caption.font(), c.text_dim)
        .size()
        .x;
    let mut end = right;
    let figures = [
        longest
            .filter(|ms| *ms > 0)
            .map(|ms| (super::header::took(ms), c.text_primary)),
        tokens.map(|n| {
            let n = format_count(n as f64);
            (tf("chat", "agent_tokens", &[("tokens", &n)]), c.text_dim)
        }),
    ];
    for (text, color) in figures.into_iter().flatten() {
        let (g, color) = layout(text, color);
        if end - g.size().x - 16. < x + wanted {
            break;
        }
        end -= g.size().x;
        let at = pos2(end, cy - g.size().y / 2.);
        ui.painter().galley(at, g, color);
        end -= 16.;
    }
    let room = end - x;
    put(&mut x, &counts, Type::Caption.font(), c.text_dim, room);
    if briefs.iter().any(|b| b.state == TaskState::Progress) {
        let second = std::time::Duration::from_secs(1);
        ui.ctx().request_repaint_after(second);
    }
    let aria = match expanded {
        true => "disclosure_collapse_aria",
        false => "disclosure_expand_aria",
    };
    let aria = tf("chat", aria, &[("label", &label)]);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &aria));
    let more = briefs.len().saturating_sub(MAX_GLYPHS);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let clicked = resp.clicked();
    if more > 0 {
        resp.on_hover_text(tf("chat", "agents_overflow_aria", &[("count", &more)]));
    }
    (clicked, stop)
}
