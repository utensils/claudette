//! An open card: which model and why, what the
//! agent was asked, what it thought, its calls and its answer.
use std::sync::Arc;

use egui::{Color32, Id, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2};

use super::model::{Call, CardData, Saved};
use crate::chat_state::steps::{self, Outcome, Step};
use crate::format::format_count;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::markdown::{self, Block};
use crate::ui::primitives::{label, text, text_font};
use crate::ui::{icons, text_search};
use crate::views::chat::{tool_chip, transcript};

/// The latest calls are what a live reader watches.
const VISIBLE_CALLS: usize = 8;
/// Length and height a longer result is cut to.
const CLAMP_CHARS: usize = 1200;
const CLAMP_HEIGHT: f32 = 180.;
const LINE: f32 = 17.;

fn role(ui: &mut Ui, t: &ThemeTokens, name: &str) {
    label(ui, text(name, Type::Caption, t.c.text_muted));
}

/// The "show more" link.
fn link(ui: &mut Ui, t: &ThemeTokens, name: &str) -> bool {
    let rich = text_font(name, mono(11., Weight::Regular), t.c.accent_primary);
    let resp = ui
        .add(egui::Label::new(rich).sense(Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() || resp.has_focus() {
        let line = Stroke::new(1., t.c.accent_primary);
        let y = resp.rect.bottom() - 1.;
        ui.painter().hline(resp.rect.x_range(), y, line);
    }
    resp.clicked()
}

/// A choice kept for the session. Search shows everything regardless.
fn flip(ui: &Ui, id: Id, now: bool) {
    transcript::hold::hold(ui);
    ui.data_mut(|d| d.insert_temp(id, !now));
}

fn facts(ui: &mut Ui, t: &ThemeTokens, d: &CardData) {
    if d.model.is_none() && d.tokens.is_none() && d.window.is_none() {
        return;
    }
    let c = &t.c;
    let count = |n: i64| format_count(n as f64);
    let why = d.model.and_then(|_| d.why());
    let hint = tr("chat", "agent_fact_tokens_hint");
    let rows = [
        (d.model.map(str::to_owned), "agent_fact_model", None),
        (why, "agent_fact_why", None),
        (d.tokens.map(count), "agent_fact_tokens", Some(hint)),
        (d.window.map(count), "agent_fact_context_window", None),
    ];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(24., 4.);
        for (value, key, hint) in rows {
            let Some(value) = value else { continue };
            let p = ui.painter();
            let name = p.layout_no_wrap(tr("chat", key).into(), Type::Caption.font(), c.text_muted);
            let ty = if key == "agent_fact_why" {
                Type::Caption
            } else {
                Type::Meta
            };
            let model = key == "agent_fact_model";
            let shown = match model {
                true => super::model_label(&value),
                false => value.clone(),
            };
            let g = p.layout_no_wrap(shown, ty.font(), c.text_dim);
            let w = name.size().x.max(g.size().x + if model { 26. } else { 0. });
            let size = vec2(w.min(ui.max_rect().width()), 38.);
            let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
            let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(r));
            p.galley(r.min, name, c.text_muted);
            let y = r.top() + 29.;
            if model {
                let slot = Rect::from_min_max(pos2(r.left(), y - 8.), pos2(r.right(), y + 8.));
                super::chip(ui, t, slot, &value, d.source == Some("parent"));
            } else {
                p.galley(pos2(r.left(), y - g.size().y / 2.), g, c.text_dim);
            }
            if let Some(hint) = hint {
                resp.on_hover_text(hint);
            }
        }
    });
}

fn step(ui: &mut Ui, t: &ThemeTokens, root: Option<&str>, s: &Step, age: Option<String>) {
    let c = &t.c;
    let font = || mono(11., Weight::Regular);
    let line = |ui: &Ui, text: &str, color| tool_chip::wrapped(ui, text, font(), color, 1e6).0;
    let bounds = ui.available_rect_before_wrap();
    let (left, mut right) = (bounds.left(), bounds.left() + ui.available_width());
    let age = age.map(|a| {
        let g = line(ui, &a, c.text_faint);
        let at = right - g.size().x;
        right -= g.size().x.max(28.) + 8.;
        (at, g)
    });
    let side = GlyphSize::X1.side();
    right -= side;
    let state_x = right;
    right -= 8.;

    let (icon, tint) = match s.change {
        Some(_) => ("edit", c.text_faint),
        None => (tool_chip::tool_glyph(&s.tool), c.text_muted),
    };
    let name = match s.change {
        Some(_) => line(ui, tr("chat", "edit_summary_editing"), c.text_dim),
        None => line(ui, &s.tool, c.text_faint),
    };
    let name_x = left + 22.;
    let mut x = name_x + name.size().x + 8.;
    if s.change.is_none() {
        // A space goes before the summary as well.
        x += line(ui, " ", c.text_faint).size().x;
    }
    let (body, color) = match &s.change {
        Some(e) if e.files > 1 => (
            tf("chat", "edit_summary_files", &[("count", &e.files)]),
            c.accent_primary,
        ),
        Some(e) => (steps::relativize(&e.path, root), c.accent_primary),
        None => (steps::relativize(&s.summary, root), c.text_faint),
    };
    let stats = s.change.as_ref();
    let stats = stats.map(|e| tool_chip::stats(ui, t, e.added, e.removed, 11.));
    let room = right - x - stats.as_ref().map_or(0., |g| g.size().x + 6.);
    let (body, hit) = tool_chip::wrapped(ui, &body, font(), color, room);
    let size = vec2(bounds.width(), body.size().y.max(LINE));
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let top = r.top();
    let middle = top + LINE / 2.;
    let square =
        |x: f32, side: f32| Rect::from_min_size(pos2(x, middle - side / 2.), Vec2::splat(side));
    let p = ui.painter();
    icons::paint(p, square(left, 14.), icon, tint);
    p.galley(pos2(name_x, top), name, c.text_faint);
    text_search::locate(hit, &body, top);
    let end = pos2(x + body.size().x + 6., top + body.size().y - LINE);
    p.galley(pos2(x, top), body, color);
    if let Some(g) = stats {
        p.galley(end, g, c.text_dim);
    }
    if let Some((x, g)) = age {
        p.galley(pos2(x, top), g, c.text_faint);
    }
    let state = match s.outcome {
        Outcome::Running => AgentState::Running,
        Outcome::Done => AgentState::Done,
        Outcome::Failed => AgentState::Stopped,
    };
    agent_status::paint(ui, square(state_x, side), t, state, GlyphSize::X1, true);
}

fn calls(ui: &mut Ui, t: &ThemeTokens, id: Id, d: &CardData, all: &[Arc<Step>]) {
    let id = id.with("calls");
    let every = ui.data(|m| m.get_temp::<bool>(id)).unwrap_or(false);
    let hidden = if every || text_search::active() {
        0
    } else {
        all.len().saturating_sub(VISIBLE_CALLS)
    };
    let count = all.len();
    if hidden > 0 {
        role(
            ui,
            t,
            &tf("chat", "agent_latest_calls", &[("count", &count)]),
        );
    } else {
        role(ui, t, tr("chat", "agent_nested_tool_calls"));
    }
    ui.add_space(4.);
    let root = super::root(ui);
    let now = chrono::Utc::now().timestamp_millis();
    ui.spacing_mut().item_spacing.y = 2.;
    for s in &all[hidden..] {
        // Ages say something only while the agent works.
        let at = s.started.filter(|_| d.running());
        let age = at.map(|at| steps::recency(now - at, false, true).0);
        step(ui, t, root.as_deref(), s, age);
    }
    let more = tf("chat", "agent_show_all_calls", &[("count", &count)]);
    let clicked = if hidden > 0 {
        link(ui, t, &more)
    } else if every && count > VISIBLE_CALLS {
        link(ui, t, tr("chat", "agent_show_fewer_calls"))
    } else {
        false
    };
    if clicked {
        flip(ui, id, every);
    }
}

/// Parsed once per result.
#[derive(Default)]
struct Parser;

impl egui::cache::ComputerMut<(&str, &str), Arc<Vec<Block>>> for Parser {
    fn compute(&mut self, (_, text): (&str, &str)) -> Arc<Vec<Block>> {
        Arc::new(markdown::parse_blocks(text))
    }
}

/// Fade the last part of `r` into what is behind it.
fn fade(ui: &Ui, r: Rect, fill: Color32) {
    let mut mesh = egui::Mesh::default();
    let top = r.top() + r.height() * 0.7;
    for (y, color) in [(top, Color32::TRANSPARENT), (r.bottom(), fill)] {
        mesh.colored_vertex(pos2(r.left(), y), color);
        mesh.colored_vertex(pos2(r.right(), y), color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    ui.painter().add(mesh);
}

fn result(ui: &mut Ui, t: &ThemeTokens, id: Id, call: &Call, d: &CardData, fill: Color32) {
    let id = id.with("result");
    role(ui, t, tr("chat", "agent_nested_result"));
    ui.add_space(4.);
    let blocks = ui.ctx().memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Arc<Vec<Block>>, Parser>>()
            .get((call.id, d.result))
            .clone()
    });
    let style = markdown::Style {
        size: 12.,
        line_height: 18.,
        color: t.c.text_muted,
        ..markdown::Style::chat(t)
    };
    let long = d.result.chars().nth(CLAMP_CHARS).is_some() && !text_search::active();
    let full = ui.data(|m| m.get_temp::<bool>(id)).unwrap_or(false);
    if !long || full {
        markdown::render_blocks(ui, t, &blocks, &style, (call.id, "result"));
    } else {
        let r = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), CLAMP_HEIGHT));
        let tall = Rect::from_min_size(r.min, vec2(r.width(), 1e5));
        let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(tall));
        child.set_clip_rect(ui.clip_rect().intersect(r));
        markdown::render_blocks(&mut child, t, &blocks, &style, (call.id, "result"));
        let height = child.min_rect().height().min(CLAMP_HEIGHT);
        let (r, _) = ui.allocate_exact_size(vec2(r.width(), height), Sense::hover());
        if height >= CLAMP_HEIGHT {
            fade(ui, r, fill);
        }
    }
    if long {
        ui.add_space(4.);
        let name = if full {
            "agent_result_show_less"
        } else {
            "agent_result_show_more"
        };
        if link(ui, t, tr("chat", name)) {
            flip(ui, id, full);
        }
    }
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    cs: &str,
    call: &Call,
    d: &CardData,
    saved: &Saved,
    fill: Color32,
) {
    let id = Id::unique(("subagent-body", cs, call.id));
    let margin = egui::Margin {
        left: 36,
        right: 0,
        top: 6,
        bottom: 8,
    };
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let mut first = true;
        let mut section = |ui: &mut Ui, draw: &mut dyn FnMut(&mut Ui)| {
            if !std::mem::take(&mut first) {
                ui.add_space(8.);
            }
            ui.vertical(|ui| draw(ui));
        };
        if d.model.is_some() || d.tokens.is_some() || d.window.is_some() {
            section(ui, &mut |ui| facts(ui, t, d));
        }
        if !d.prompt.is_empty() {
            section(ui, &mut |ui| {
                role(ui, t, tr("chat", "agent_nested_prompt"));
                ui.add_space(4.);
                let prompt = steps::relativize(d.prompt, super::root(ui).as_deref());
                let font = mono(11., Weight::Regular);
                text_search::plain(ui, &prompt, font, t.c.text_muted, 16.5);
            });
        }
        for (i, thought) in saved.thinking(d).iter().enumerate() {
            section(ui, &mut |ui| {
                let key = format!("{cs}:{}:{i}", call.id);
                transcript::thinking_block(ui, t, &key, thought, false);
            });
        }
        let steps = saved.steps(d);
        if !steps.is_empty() {
            section(ui, &mut |ui| calls(ui, t, id, d, steps));
        }
        if !d.result.is_empty() {
            section(ui, &mut |ui| result(ui, t, id, call, d, fill));
        }
    });
}
