//! The card's parts: header, rail, agent rows and
//! the script. Everything is 11px on a 17px line.
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Galley, Id, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use super::{Counts, Meta, counts, terminal};
use crate::backend::turn::progress::Card;
use crate::format::{format_count, format_elapsed};
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{paint_focus_ring, radius, truncated};
use claudette::agent::WorkflowAgentProgress as Agent;

const LINE: f32 = 17.05;
const GAP: f32 = 8.;
/// The card's side padding, which the header's fill and the rail reach over.
pub(super) const PAD: f32 = 12.;

/// One coloured span of a row's right-hand facts.
struct Fact {
    text: String,
    color: Color32,
    italic: bool,
}

fn fact(text: String, color: Color32) -> Fact {
    let italic = false;
    Fact {
        text,
        color,
        italic,
    }
}

fn facts(ui: &Ui, facts: &[Fact]) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    for (i, f) in facts.iter().enumerate() {
        let format = TextFormat {
            font_id: sans(11., Weight::Regular),
            color: f.color,
            italics: f.italic,
            ..Default::default()
        };
        job.append(&f.text, if i == 0 { 0. } else { GAP }, format);
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

/// `text` cut to `right` and centred on `y`. Returns where it ends.
fn put(ui: &Ui, x: f32, right: f32, y: f32, text: &str, font: FontId, color: Color32) -> f32 {
    let g = truncated(ui, text, font, color, (right - x).max(1.));
    let end = x + g.size().x;
    ui.painter().galley(pos2(x, y - g.size().y / 2.), g, color);
    end
}

pub(super) fn header(ui: &mut Ui, t: &ThemeTokens, meta: &Meta, card: &Card, open: bool) -> bool {
    let (c, n) = (&t.c, counts(&card.agents));
    let (r, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 2. * GAP + LINE), Sense::click());
    let full = r.expand2(vec2(PAD, 0.));
    if resp.hovered() {
        ui.painter()
            .rect_filled(full, radius(t.radii.md - 1.), c.hover_bg_subtle);
    }
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), full.shrink(2.), t.radii.md, t);
    }
    let mut badge = Vec::new();
    if meta.resumed {
        badge.push(fact(tr("chat", "workflow_resumed").into(), c.text_faint));
    }
    if n.errors > 0 {
        let text = tf("chat", "agents_failed", &[("count", &n.errors)]);
        badge.push(fact(text, c.accent_error));
    }
    if n.total > 0 {
        let of = [
            ("done", &n.done as &dyn std::fmt::Display),
            ("total", &n.total),
        ];
        let text = tf("chat", "workflow_agents_progress", &of);
        badge.push(fact(text, c.text_muted));
    }
    if n.tokens > 0 {
        badge.push(fact(format_count(n.tokens as f64), c.text_muted));
    }
    let badge = facts(ui, &badge);
    let y = r.center().y;
    let mut right = r.right();
    if badge.size().x > 0. {
        right -= badge.size().x;
        let at = pos2(right, y - badge.size().y / 2.);
        ui.painter().galley(at, badge, c.text_muted);
        right -= GAP;
    }
    let chevron = Rect::from_center_size(pos2(r.left() + 4., y), Vec2::splat(10.));
    icons::text_chevron(ui.painter(), chevron, !open, c.text_faint);
    let x = r.left() + 17.8;
    let fg = c.text_primary;
    let end = put(ui, x, right, y, "Workflow", sans(11., Weight::Medium), fg);
    let font = mono(11., Weight::Regular);
    put(ui, end + GAP, right, y, &meta.title, font, fg);
    let label = tf(
        "chat",
        if open {
            "workflow_collapse_aria"
        } else {
            "workflow_expand_aria"
        },
        &[("name", &meta.title)],
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let help = meta.description.as_deref().unwrap_or(&meta.title);
    resp.on_hover_text(help).clicked()
}

/// The rail: how many of the agents have ended.
pub(super) fn rail(ui: &mut Ui, t: &ThemeTokens, n: &Counts, finished: bool, title: &str) {
    let c = &t.c;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 2.), Sense::hover());
    let name = tf("chat", "workflow_progress_aria", &[("name", &title)]);
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, &name);
        info.value = Some(n.done as f64);
        info
    });
    let mut r = r.expand2(vec2(PAD, 0.));
    let color = if n.errors > 0 {
        c.accent_error
    } else if finished {
        c.accent_success
    } else {
        c.accent_primary
    };
    ui.painter().rect_filled(r, 0., c.divider);
    r.set_width(r.width() * n.done as f32 / n.total as f32);
    ui.painter().rect_filled(r, 0., color);
}

/// Phase title: small caps with a rule to the edge.
pub(super) fn phase(ui: &mut Ui, t: &ThemeTokens, name: &str) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::hover());
    let mut job = LayoutJob::default();
    let format = TextFormat {
        font_id: sans(11., Weight::Medium),
        color: t.c.text_dim,
        extra_letter_spacing: 0.44,
        ..Default::default()
    };
    job.append(&name.to_uppercase(), 0., format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width());
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let (x, y) = (r.left() + g.size().x + GAP, r.center().y);
    ui.painter()
        .galley(pos2(r.left(), y - g.size().y / 2.), g, t.c.text_dim);
    if x < r.right() {
        let line = Stroke::new(1., t.c.divider);
        ui.painter().hline(x..=r.right(), y, line);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
}

/// A saved run's unfinished agents show no time.
fn elapsed(ui: &Ui, a: &Agent, live: bool) -> Option<u64> {
    if a.duration_ms.is_some() || !live || terminal(a) {
        return a.duration_ms;
    }
    let ms = chrono::Utc::now().timestamp_millis() - a.started_at?;
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
    Some(ms.max(0) as u64)
}

pub(super) fn agent(ui: &mut Ui, t: &ThemeTokens, a: &Agent, live: bool) {
    let c = &t.c;
    let given = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
    let tool = || given(&a.last_tool_name).map(|name| format!("{name}…"));
    let detail = match given(&a.error) {
        Some(e) => Some((e, c.accent_error)),
        None => given(&a.last_tool_summary)
            .or_else(tool)
            .map(|s| (s, c.text_faint)),
    };
    // The second line keeps the grid's 8px row gap.
    let height = if detail.is_some() { 47.6 } else { 22.5 };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let label = if a.label.is_empty() {
        tf("chat", "workflow_agent_fallback", &[("index", &a.index)])
    } else {
        a.label.clone()
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
    if !ui.is_rect_visible(r) {
        return;
    }
    let (state, name) = match a.state.as_str() {
        "done" => (AgentState::Done, "task_state_done"),
        "error" => (AgentState::Stopped, "task_state_error"),
        "progress" => (AgentState::Running, "task_state_progress"),
        "stopped" => (AgentState::Sleeping, "task_state_stopped"),
        _ => (AgentState::Idle, "task_state_queued"),
    };
    let y = r.top() + 1. + LINE / 2.;
    let g = GlyphSize::X1;
    let glyph = Rect::from_min_size(pos2(r.left(), y - g.side() / 2.), Vec2::splat(g.side()));
    agent_status::paint(ui, glyph, t, state, g, live);
    ui.interact(glyph, resp.id.with("state"), Sense::hover())
        .on_hover_text(tr("chat", name));

    let mut meta = Vec::new();
    let mut add = |text: String| meta.push(fact(text, c.text_faint));
    if a.cached == Some(true) {
        add(tr("chat", "workflow_cached").into());
    }
    if let Some(n) = a.attempt.filter(|n| *n > 1) {
        add(tf("chat", "workflow_retry", &[("attempt", &n)]));
    }
    if let Some(flag) = given(&a.isolation) {
        add(flag);
    }
    if let Some(n) = a.tokens.filter(|n| *n > 0) {
        add(format_count(n as f64));
    }
    if let Some(n) = a.tool_calls.filter(|n| *n > 0) {
        let key = if n == 1 {
            "workflow_tools_one"
        } else {
            "workflow_tools_other"
        };
        add(tf("chat", key, &[("count", &n)]));
    }
    if let Some(ms) = elapsed(ui, a, live) {
        add(format_elapsed((ms / 1000).max(1)));
    }
    let mut badges = meta.iter_mut();
    if a.cached == Some(true)
        && let Some(f) = badges.next()
    {
        f.italic = true;
    }
    if a.attempt.is_some_and(|n| n > 1)
        && let Some(f) = badges.next()
    {
        f.color = c.accent_warning;
    }
    let meta = facts(ui, &meta);
    let mut right = r.right();
    if meta.size().x > 0. {
        right -= meta.size().x;
        let at = pos2(right, y - meta.size().y / 2.);
        ui.painter().galley(at, meta, c.text_faint);
        right -= GAP;
    }
    let x = r.left() + 21.;
    let fg = if terminal(a) {
        c.text_muted
    } else {
        c.text_primary
    };
    put(ui, x, right, y, &label, mono(11., Weight::Regular), fg);
    let mut help = given(&a.prompt_preview).unwrap_or(label);
    if let Some((detail, fg)) = detail {
        let font = sans(11., Weight::Regular);
        put(ui, x, r.right(), r.top() + 38., &detail, font, fg);
        help = format!("{help}\n\n{detail}");
    }
    if let Some(why) = given(&a.last_attempt_reason) {
        help = format!("{help}\n\n{why}");
    }
    resp.on_hover_text(help);
}

/// The script source, folded until asked for.
pub(super) fn script(ui: &mut Ui, t: &ThemeTokens, id: Id, script: &str) {
    let c = &t.c;
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let count = script.split('\n').count();
    let key = if count == 1 {
        "workflow_script_one"
    } else {
        "workflow_script_other"
    };
    let title = tf("chat", key, &[("count", &count)]);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::hover());
    let resp = ui.interact(r, id.with("toggle"), Sense::click());
    let fg = if resp.hovered() {
        c.text_primary
    } else {
        c.text_dim
    };
    let y = r.center().y;
    let chevron = Rect::from_center_size(pos2(r.left() + 2.5, y), Vec2::splat(10.));
    icons::text_chevron(ui.painter(), chevron, !open, c.text_faint);
    let font = sans(11., Weight::Regular);
    put(ui, r.left() + 7.5, r.right(), y, &title, font, fg);
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), r, 4., t);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &title));
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        open = !open;
        crate::views::chat::transcript::hold::hold(ui);
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if !open {
        return;
    }
    ui.add_space(GAP);
    egui::Frame::NONE
        .fill(c.terminal_bg)
        .corner_radius(radius(t.radii.sm))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::both()
                .id_salt(id)
                .max_height(320. - 2. * GAP)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut job = LayoutJob::default();
                    let format = TextFormat {
                        font_id: mono(11., Weight::Regular),
                        color: c.text_muted,
                        line_height: Some(15.4),
                        ..Default::default()
                    };
                    job.append(script, 0., format);
                    ui.add(egui::Label::new(job).extend().selectable(true));
                });
        });
}
