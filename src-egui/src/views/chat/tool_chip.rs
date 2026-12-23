//! One tool call in the transcript: what it is, what
//! it was asked, how it went and, with `extended_tool_call_output` on, its
//! whole input and output.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Color32, CursorIcon, FontId, Galley, Id, Pos2, Rect, Response, ScrollArea, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use super::{tool_groups, tool_text};
use crate::chat_state::edits::{self, Edits};
use crate::file_links;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::blocks::BlockHost;
use crate::ui::primitives::radius;
use crate::ui::syntax::{self, Flavor, Lang, LineState};
use crate::ui::{icons, text_search};

/// The `extended_tool_call_output` app setting.
const EXTENDED: &str = "extended_tool_call_output";

pub fn extended(settings: &std::collections::HashMap<String, String>) -> bool {
    settings.get(EXTENDED).is_some_and(|v| v == "true")
}

const LINE: f32 = 17.;
/// Longest input or output laid out when a row is open.
const MAX_DETAIL: usize = 60_000;

/// What the row sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A box of its own.
    Boxed,
    /// One of the flush rows of `tool_display_mode = inline`.
    Inline,
    /// A row of a group card. `mcp`: the card's header names the server.
    /// `last`: its corners follow the card's.
    Group { mcp: bool, last: bool },
}

impl Place {
    fn pad(self) -> Vec2 {
        match self {
            Self::Boxed => vec2(10., 4.),
            Self::Inline => vec2(8., 2.),
            Self::Group { .. } => vec2(10., 5.),
        }
    }
}

pub struct Call<'a> {
    /// Keeps the row open or closed across frames.
    pub key: &'a str,
    pub name: &'a str,
    pub input: &'a str,
    pub result: Option<&'a str>,
    pub is_error: bool,
    pub running: bool,
}

/// `toolGlyphName`.
pub fn tool_glyph(name: &str) -> &'static str {
    match name {
        "Read" | "NotebookRead" => "file-text",
        "Glob" | "Grep" | "LS" | "ToolSearch" => "search",
        "Edit" | "MultiEdit" | "NotebookEdit" | "apply_patch" => "file-edit",
        "Write" => "file-new",
        "Bash" | "BashOutput" | "KillShell" | "PowerShell" => "terminal",
        "WebSearch" | "WebFetch" => "web",
        "Task" | "Agent" => "sub-agent",
        "Skill" => "skill",
        "Workflow" => "workflow",
        "TodoWrite" | "update_steps" => "lines",
        "AskUserQuestion" => "help",
        "ExitPlanMode" => "docs",
        _ if name.starts_with("mcp__") => "connector",
        _ => "tools",
    }
}

/// A call's name and input. Hashed by length once it streams: every delta
/// makes the input longer.
#[derive(Clone, Copy)]
struct Key<'a>(&'a Call<'a>);

impl Hash for Key<'_> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.0.key, self.0.name, self.0.input.len()).hash(h);
    }
}

#[derive(Default)]
struct Parsed {
    summary: String,
    edits: Option<Edits>,
}

#[derive(Default)]
struct Parser;

impl egui::cache::ComputerMut<Key<'_>, Arc<Parsed>> for Parser {
    fn compute(&mut self, Key(call): Key<'_>) -> Arc<Parsed> {
        let input = serde_json::from_str(call.input).unwrap_or_default();
        Arc::new(Parsed {
            summary: tool_text::summary(call.name, &input),
            edits: Edits::merge(edits::of(call.name, &input)),
        })
    }
}

fn parsed(ui: &Ui, call: &Call) -> Arc<Parsed> {
    ui.ctx().memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Arc<Parsed>, Parser>>()
            .get(Key(call))
            .clone()
    })
}

type Runs = Arc<Vec<(syntax::Kind, String)>>;

/// The expanded input, tokenized.
#[derive(Default)]
struct Highlighter;

impl egui::cache::ComputerMut<Key<'_>, (Runs, Lang)> for Highlighter {
    fn compute(&mut self, Key(call): Key<'_>) -> (Runs, Lang) {
        let input = serde_json::from_str(call.input).unwrap_or_default();
        let (text, lang) = tool_text::details(call.name, call.input, &input);
        let lang = Lang::from_hint(lang);
        let mut state = LineState::default();
        let mut runs = Vec::new();
        for line in clip(&text).split('\n') {
            if !runs.is_empty() {
                runs.push((syntax::Kind::Plain, "\n".to_owned()));
            }
            runs.extend(syntax::highlight_line(line, lang, &mut state));
        }
        (Arc::new(runs), lang)
    }
}

fn clip(text: &str) -> &str {
    let end = (0..=text.len().min(MAX_DETAIL)).rev();
    &text[..end
        .into_iter()
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(0)]
}

/// Reveal groups containing matching tool rows. A common query should
/// never expand every raw request and response in an agent session.
pub(super) fn matches(name: &str, input: &str) -> bool {
    text_search::active() && {
        let input = serde_json::from_str(input).unwrap_or_default();
        text_search::reveal(name) || text_search::reveal(&tool_text::summary(name, &input))
    }
}

/// Paths inside the worktree read as relative ones.
pub(super) fn relative<'a>(host: Option<&BlockHost>, text: &'a str) -> &'a str {
    let root = host.and_then(|h| h.worktree.as_deref()?.to_str());
    root.and_then(|root| text.strip_prefix(root))
        .and_then(|rest| rest.strip_prefix(['/', '\\']))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(text)
}

/// Text wrapped to `width`, with search hits marked.
pub(super) fn wrapped(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> (Arc<Galley>, Option<usize>) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(40.);
    job.wrap.break_anywhere = false;
    job.append(
        text,
        0.,
        TextFormat {
            font_id: font,
            color,
            line_height: Some(LINE),
            ..Default::default()
        },
    );
    let hit = text_search::mark(&mut job);
    (ui.fonts_mut(|f| f.layout_job(job)), hit)
}

/// `+3 −1`.
pub(super) fn stats(
    ui: &Ui,
    t: &ThemeTokens,
    added: usize,
    removed: usize,
    size: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    for (gap, text, color) in [
        (0., format!("+{added}"), t.c.diff_added_text),
        (4., format!("\u{2212}{removed}"), t.c.diff_removed_text),
    ] {
        let font_id = mono(size, Weight::Regular);
        job.append(
            &text,
            gap,
            TextFormat {
                font_id,
                color,
                line_height: Some(LINE),
                ..Default::default()
            },
        );
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

pub fn tool_chip(ui: &mut Ui, t: &ThemeTokens, place: Place, extended: bool, call: &Call) {
    if call.name == "Skill" {
        return skill(ui, t, place, call);
    }
    let gap = if place == Place::Boxed { 4. } else { 0. };
    ui.add_space(gap);
    let back = ui.painter().add(Shape::Noop);
    let (rect, hovered, open) = header(ui, t, place, extended, call);
    let lower = match place {
        Place::Boxed => 6.,
        Place::Group { last: true, .. } => t.radii.lg - 1.,
        _ => 0.,
    };
    let r = egui::CornerRadius {
        sw: lower as u8,
        se: lower as u8,
        ..radius(if place == Place::Boxed { 6. } else { 0. })
    };
    let mut area = rect;
    if open {
        let lower = egui::CornerRadius { nw: 0, ne: 0, ..r };
        area.max.y = details(ui, t, rect, lower, call);
    }
    let mut shapes = Vec::new();
    if hovered && place != Place::Inline {
        let r = if open { radius(0.) } else { r };
        shapes.push(Shape::rect_filled(rect, r, t.c.hover_bg_subtle));
    }
    if place == Place::Boxed {
        let color = if hovered { t.c.text_faint } else { t.c.divider };
        shapes.push(Shape::rect_stroke(
            area,
            r,
            Stroke::new(1., color),
            StrokeKind::Inside,
        ));
    }
    ui.painter().set(back, Shape::Vec(shapes));
    ui.add_space(gap);
}

/// The row itself. Returns its rect, and whether it is hovered and open.
fn header(
    ui: &mut Ui,
    t: &ThemeTokens,
    place: Place,
    extended: bool,
    call: &Call,
) -> (Rect, bool, bool) {
    let c = &t.c;
    let id = Id::unique(("tool", call.key));
    let mut open = extended && ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let parsed = parsed(ui, call);
    // Document rows summarize what came back, not what was asked.
    let doc_row = call
        .result
        .and_then(|r| crate::views::chat::doc_card::row_summary(call.name, r));
    let summary = doc_row.as_deref().unwrap_or(&parsed.summary);
    let host = crate::ui::blocks::current_host(ui.ctx());
    let pad = place.pad();
    let left = ui.available_rect_before_wrap().left();
    let right = left + ui.available_width();
    let font = mono(11., Weight::Regular);
    let line = |ui: &Ui, s: &str, font: FontId, fg| wrapped(ui, s, font, fg, f32::INFINITY).0;

    // The end of the row, so the text knows its room.
    let grouped = matches!(place, Place::Group { .. });
    let lines = call
        .result
        .filter(|_| grouped)
        .and_then(|r| tool_text::read_lines(call.name, r))
        .map(|n| {
            let label = tf("chat", "tool_meta_lines", &[("count", &n)]);
            line(ui, &label, font.clone(), c.text_dim)
        });
    let state = match (call.running && call.result.is_none(), call.is_error) {
        (true, _) => Some(AgentState::Running),
        (_, true) => Some(AgentState::Stopped),
        _ => grouped.then_some(AgentState::Done),
    };
    let glyph = GlyphSize::X1.side();
    let mut end = right - pad.x;
    let status_x = state.map(|_| {
        end -= glyph;
        end
    });
    let lines = lines.map(|g| {
        end -= g.size().x + if state.is_some() { 8. } else { 0. };
        (end, g)
    });
    if end < right - pad.x {
        end -= 8.;
    }

    let mut x = left + pad.x;
    let toggle_x = extended.then(|| {
        x += 22.;
        x - 22.
    });
    let icon = match (&parsed.edits, place) {
        (Some(_), _) => Some(("edit", c.text_faint)),
        (None, Place::Group { mcp: true, .. }) => None,
        _ => Some((tool_glyph(call.name), c.text_muted)),
    };
    let icon = icon.map(|(name, fg)| {
        x += 20.;
        (x - 20., name, fg)
    });
    let name = match (&parsed.edits, place) {
        (Some(_), _) => line(
            ui,
            tr("chat", "edit_summary_editing"),
            font.clone(),
            c.text_dim,
        ),
        (None, place) => {
            let bare = tool_groups::parse_mcp(call.name).map(|(_, tool)| tool);
            let shown = bare.filter(|_| matches!(place, Place::Group { mcp: true, .. }));
            let shown = shown.unwrap_or(call.name);
            line(ui, shown, mono(11., Weight::Medium), c.text_primary)
        }
    };
    let name_x = x;
    x += name.size().x + 6.;
    let target = host.as_ref().and_then(|h| target(h, call, &parsed));
    let (text, fg) = match &parsed.edits {
        Some(e) if e.files.len() > 1 => (
            tf("chat", "edit_summary_files", &[("count", &e.files.len())]),
            c.accent_primary,
        ),
        // `.cc-file-path-link` once the file is known.
        Some(e) => (
            relative(host.as_ref(), &e.files[0].path).to_owned(),
            if target.is_some() {
                c.text_primary
            } else {
                c.accent_primary
            },
        ),
        None => (relative(host.as_ref(), summary).to_owned(), c.text_faint),
    };
    let stats = parsed
        .edits
        .as_ref()
        .map(|e| stats(ui, t, e.added(), e.removed(), 11.));
    if parsed.edits.is_none() {
        // The separator `.toolSummary::before` puts in front.
        x += 13.;
    }
    let room = end - x - stats.as_ref().map_or(0., |g| g.size().x + 6.);
    let (text, hit) = wrapped(ui, &text, font, fg, room);

    let height = text.size().y.max(LINE) + 2. * pad.y;
    let (rect, resp) = ui.allocate_exact_size(vec2(right - left, height), Sense::hover());
    let top = rect.top() + pad.y;
    let middle = top + LINE / 2.;
    let hovered = ui.rect_contains_pointer(rect);
    let square =
        |x: f32, side: f32| Rect::from_min_size(pos2(x, middle - side / 2.), Vec2::splat(side));
    let p = ui.painter().clone();

    if let Some(x) = toggle_x {
        let button = square(x, 16.);
        let resp = clickable(ui, t, button, id.with("toggle"));
        let verb = if open { "Collapse" } else { "Expand" };
        let aria = format!("{verb} {} input details", call.name);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &aria));
        let fg = if resp.hovered() {
            c.text_dim
        } else {
            c.text_faint
        };
        if resp.hovered() {
            p.rect_filled(button, radius(4.), c.hover_bg_subtle);
        }
        let chevron = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        icons::paint(&p, button.shrink(1.), chevron, fg);
        if resp.clicked() {
            open = !open;
            super::transcript::hold::hold(ui);
            ui.data_mut(|d| d.insert_temp(id, open));
        }
    }
    if let Some((x, name, fg)) = icon {
        icons::paint(&p, square(x, 14.), name, fg);
    }
    p.galley(pos2(name_x, top), name, c.text_primary);
    let text_rect = Rect::from_min_size(pos2(x, top), text.size());
    text_search::locate(hit, &text, top);
    if let (Some(host), Some(target)) = (&host, target) {
        open_link(ui, t, host, target, &parsed, (text_rect, &text), id);
    } else {
        p.galley(text_rect.min, text.clone(), fg);
    }
    if let Some(stats) = stats {
        let at = pos2(text_rect.right() + 6., text_rect.bottom() - LINE);
        p.galley(at, stats, c.text_dim);
    }
    if let Some((x, lines)) = lines {
        p.galley(pos2(x, top), lines, c.text_dim);
    }
    if let (Some(x), Some(state)) = (status_x, state) {
        let at = square(x, glyph);
        agent_status::paint(ui, at, t, state, GlyphSize::X1, true);
        let tip = if call.is_error {
            "Error"
        } else {
            state.label()
        };
        ui.interact(at, id.with("status"), Sense::hover())
            .on_hover_text(tip);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{} {summary}", call.name))
    });
    (rect, hovered, open)
}

fn clickable(ui: &Ui, t: &ThemeTokens, rect: Rect, id: Id) -> Response {
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), rect, 4., t);
    }
    resp
}

/// The file an edit or a read names, when the worktree has it.
fn target(host: &BlockHost, call: &Call, parsed: &Parsed) -> Option<file_links::Target> {
    let raw = match &parsed.edits {
        Some(e) if e.files.len() == 1 => e.files[0].path.as_str(),
        None if matches!(call.name, "Read" | "NotebookRead" | "read_file") => &parsed.summary,
        _ => return None,
    };
    file_links::resolve(host, raw, file_links::Origin::Tool)
}

/// The row's path. It opens on click; an edit's looks like a link at rest.
fn open_link(
    ui: &Ui,
    t: &ThemeTokens,
    host: &BlockHost,
    target: file_links::Target,
    parsed: &Parsed,
    (rect, text): (Rect, &Arc<Galley>),
    id: Id,
) {
    let c = &t.c;
    let resp = clickable(ui, t, rect, id.with("file"));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &target.path));
    let p = ui.painter();
    let line = if resp.hovered() {
        p.galley_with_override_text_color(rect.min, text.clone(), c.accent_primary);
        Some(c.accent_primary)
    } else {
        p.galley(rect.min, text.clone(), c.text_primary);
        let edit = parsed.edits.is_some();
        edit.then(|| c.accent_primary.gamma_multiply(0.35))
    };
    for row in text.rows.iter().filter(|_| line.is_some()) {
        let row = row.rect().translate(rect.min.to_vec2());
        let line = Stroke::new(1., line.unwrap_or_default());
        p.hline(row.x_range(), row.bottom() - 2.5, line);
    }
    if resp.clicked() {
        target.open(ui, host, parsed.edits.is_some());
    }
}

/// The open row's input and output. Returns its bottom.
fn details(
    ui: &mut Ui,
    t: &ThemeTokens,
    row: Rect,
    corners: egui::CornerRadius,
    call: &Call,
) -> f32 {
    let c = &t.c;
    let (runs, lang) = ui.ctx().memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<(Runs, Lang), Highlighter>>()
            .get(Key(call))
            .clone()
    });
    let format = |color| TextFormat {
        font_id: mono(11., Weight::Regular),
        color,
        line_height: Some(16.5),
        ..Default::default()
    };
    let back = ui.painter().add(Shape::Noop);
    let resp = egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: 38,
            right: 18,
            top: 12,
            bottom: 13,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt(("tool-details", call.key))
                .max_height(320.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    let mut job = LayoutJob::default();
                    for (kind, text) in runs.iter() {
                        let color = match kind {
                            syntax::Kind::Plain => c.text_dim,
                            kind => syntax::style(*kind, lang, Flavor::Markdown, t).color,
                        };
                        job.append(text, 0., format(color));
                    }
                    ui.add(egui::Label::new(job).wrap().selectable(true));
                    if let Some(result) = call.result.filter(|r| !r.is_empty()) {
                        ui.add_space(6.);
                        let (label, fg) = match call.is_error {
                            true => ("Error", c.status_stopped),
                            false => ("Output", c.text_faint),
                        };
                        let font = sans(11., Weight::Medium);
                        ui.label(crate::ui::primitives::text_font(label, font, fg));
                        let mut job = LayoutJob::default();
                        job.append(clip(result), 0., format(c.text_dim));
                        ui.add(egui::Label::new(job).wrap().selectable(true));
                    }
                });
        })
        .response;
    let area = Rect::from_min_max(
        pos2(row.left(), row.bottom()),
        Pos2::new(row.right(), resp.rect.bottom()),
    );
    let line = Stroke::new(1., c.divider);
    ui.painter().set(
        back,
        Shape::Vec(vec![
            Shape::rect_filled(area, corners, c.chat_input_bg),
            Shape::hline(area.x_range(), area.top(), line),
        ]),
    );
    let raw = || {
        let input = serde_json::from_str(call.input).unwrap_or_default();
        tool_text::details(call.name, call.input, &input).0
    };
    let id = Id::unique(("tool-copy", call.key));
    crate::ui::markdown::copy::button(ui, t, area, id, false, raw);
    area.bottom()
}

/// `SkillActivationRow`: which skill the agent loaded.
fn skill(ui: &mut Ui, t: &ThemeTokens, place: Place, call: &Call) {
    let c = &t.c;
    let boxed = place != Place::Inline;
    let (pad, gap) = if boxed {
        (vec2(11., 7.), 4.)
    } else {
        (vec2(8., 2.), 0.)
    };
    let name = parsed(ui, call);
    ui.add_space(gap);
    let width = ui.available_width();
    let line = |ui: &Ui, s: &str, font, fg| wrapped(ui, s, font, fg, f32::INFINITY);
    let (label, _) = line(
        ui,
        tr("chat", "skill_loaded"),
        sans(12., Weight::Regular),
        c.text_faint,
    );
    // The box's text has a line of 1.55, its content's height.
    let line_h = if boxed { 18.6 } else { LINE };
    let room = width - 2. * pad.x - 26. - label.size().x;
    let (skill, hit) = wrapped(
        ui,
        &name.summary,
        mono(12., Weight::Medium),
        c.text_primary,
        room,
    );
    let height = skill.size().y.max(line_h) + 2. * pad.y;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    if boxed {
        let color = if resp.hovered() {
            c.text_faint
        } else {
            c.divider
        };
        ui.painter()
            .rect_stroke(rect, radius(6.), Stroke::new(1., color), StrokeKind::Inside);
    }
    let at = rect.min + pad + vec2(0., (line_h - LINE) / 2.);
    let icon = Rect::from_min_size(at + vec2(0., (LINE - 14.) / 2.), Vec2::splat(14.));
    icons::paint(ui.painter(), icon, "skill", c.text_muted);
    let label_w = label.size().x;
    ui.painter().galley(at + vec2(20., 0.), label, c.text_faint);
    text_search::locate(hit, &skill, at.y);
    ui.painter()
        .galley(at + vec2(26. + label_w, 0.), skill, c.text_primary);
    ui.add_space(gap);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_glyph() {
        assert_eq!(tool_glyph("Bash"), "terminal");
        assert_eq!(tool_glyph("mcp__github__get_issue"), "connector");
        assert_eq!(tool_glyph("Frobnicate"), "tools");
        for name in [
            "Read",
            "Grep",
            "Edit",
            "Write",
            "WebFetch",
            "Agent",
            "Skill",
            "Workflow",
            "TodoWrite",
            "AskUserQuestion",
            "ExitPlanMode",
            "mcp__a__b",
            "x",
        ] {
            assert!(icons::exists(tool_glyph(name)), "{name}");
        }
        assert!(icons::exists("edit"));
    }

    #[test]
    fn long_details_are_cut_on_a_character() {
        let long = "é".repeat(MAX_DETAIL);
        assert_eq!(clip(&long).len(), MAX_DETAIL);
        assert_eq!(clip("short"), "short");
        let odd = format!("a{long}");
        assert_eq!(clip(&odd).len(), MAX_DETAIL - 1);
    }

    #[test]
    fn worktree_paths_are_shown_relative() {
        let host = BlockHost {
            worktree: Some("/w/tree".into()),
            ..Default::default()
        };
        assert_eq!(relative(Some(&host), "/w/tree/src/a.rs"), "src/a.rs");
        assert_eq!(relative(Some(&host), "/w/trees/a.rs"), "/w/trees/a.rs");
        assert_eq!(relative(None, "/w/tree/a"), "/w/tree/a");
    }
}
