//! The cards a turn waits on: `AgentQuestionCard`,
//! `PlanApprovalCard` and `AgentApprovalCard`. They are the transcript's last
//! row and share the callout look (`.card`): `--chat-system-bg`, a 1px
//! `--accent-bg-strong` border with a 3px `--accent-primary` left rule,
//! `0 lg lg 0` corners, 16x20 padding and `--shadow-md`.

mod actions;
mod approval;
mod pending;
mod plan;
mod question;

pub(in crate::views::chat) use pending::Pending;

#[cfg(test)]
use question::collect_answers;

use egui::text::LayoutJob;
use egui::{
    Color32, CornerRadius, Frame, Id, Margin, Rect, Sense, Stroke, StrokeKind, TextEdit,
    TextFormat, Ui, pos2, vec2,
};
use serde_json::Value;

use crate::backend::{PermissionChoice, PromptInfo, PromptKind, Reply};
use crate::chat_state::{PromptForm, permission_tool_label};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{radius, text_font};

/// `.card`, also the frame of the read-only conclusion in the transcript.
pub(super) fn card_frame<R>(ui: &mut Ui, t: &ThemeTokens, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(12.);
    let r = t.radii.lg.round() as u8;
    let out = Frame::NONE
        // CSS box-shadow is clipped out of the fill. egui paints the
        // whole shadow first, so blend the tint over the chat surface.
        .fill(t.c.app_bg.blend(t.c.chat_system_bg))
        .stroke(Stroke::new(1.0, t.c.accent_bg_strong))
        .corner_radius(CornerRadius {
            nw: 0,
            sw: 0,
            ne: r,
            se: r,
        })
        .shadow(t.shadow_md.to_egui())
        .inner_margin(Margin {
            left: 22,
            right: 20,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            add(ui)
        });
    let rect = out.response.rect;
    ui.painter().rect_filled(
        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
        0.0,
        t.c.accent_primary,
    );
    ui.add_space(12.);
    out.inner
}

/// One run of text with CSS letter spacing and line height (0: the font's).
fn job(s: &str, font: egui::FontId, color: Color32, tracking: f32, line: f32) -> LayoutJob {
    let mut format = TextFormat::simple(font, color);
    format.extra_letter_spacing = tracking;
    format.line_height = (line > 0.).then_some(line);
    let mut job = LayoutJob::default();
    job.append(s, 0.0, format);
    job
}

fn wrapped_job(ui: &mut Ui, job: LayoutJob) {
    ui.add(egui::Label::new(job).wrap());
}

fn wrapped(ui: &mut Ui, s: &str, font: egui::FontId, color: Color32) {
    ui.add(egui::Label::new(text_font(s, font, color)).wrap());
}

fn tint(t: &ThemeTokens, alpha: u8) -> Color32 {
    let a = t.c.accent_primary;
    Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), alpha)
}

/// `.label`: 11px / 700 uppercase accent. Only the question has a badge.
fn card_label(ui: &mut Ui, t: &ThemeTokens, badge: Option<&str>, title: &str) {
    let a = t.c.accent_primary;
    let indent = if badge.is_some() { 24. } else { 0. };
    let mut layout = job(
        &title.to_uppercase(),
        sans(11., Weight::Bold),
        a,
        0.55,
        17.05,
    );
    layout.wrap.max_width = (ui.available_width() - indent).max(1.);
    let galley = ui.fonts_mut(|f| f.layout_job(layout));
    let height = galley.size().y.max(if badge.is_some() { 18. } else { 0. });
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, title));
    let p = ui.painter();
    if let Some(badge) = badge {
        let c = pos2(rect.left() + 9.0, rect.center().y);
        p.circle_filled(c, 9.0, tint(t, 38));
        p.text(
            c,
            egui::Align2::CENTER_CENTER,
            badge,
            sans(11.0, Weight::Bold),
            a,
        );
    }
    p.galley(
        pos2(
            rect.left() + indent,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        a,
    );
    ui.add_space(12.0);
}

/// A full-width option (`.option`): label over an optional description;
/// selected = accent border + 16% accent fill + check.
fn option_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    label: &str,
    desc: Option<&str>,
    selected: bool,
) -> bool {
    let w = ui.available_width();
    let inner = (w - 30.0).max(1.);
    let check = if selected { 20.0 } else { 0.0 };
    let a = t.c.accent_primary;
    let label_color = if selected { a } else { t.c.text_primary };
    let lay = |s: &str, size: f32, weight, color, width: f32| {
        let mut j = job(s, sans(size, weight), color, 0., size * 1.5);
        j.wrap.max_width = width.max(1.);
        ui.fonts_mut(|f| f.layout_job(j))
    };
    let lg = lay(label, 13., Weight::Medium, label_color, inner - check);
    let dg = desc.map(|d| lay(d, 12., Weight::Regular, t.c.text_dim, inner));
    let h = 22.0 + lg.size().y + dg.as_ref().map_or(0.0, |g| 2.0 + g.size().y);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    let hover = resp.hovered() && !selected;
    let (bg, border) = if selected {
        (tint(t, 41), a)
    } else if hover {
        (tint(t, 13), tint(t, 77))
    } else {
        (t.c.hover_bg_subtle, t.c.divider)
    };
    let rect = rect.translate(vec2(if hover { 2.0 } else { 0.0 }, 0.0));
    let p = ui.painter();
    p.rect(
        rect,
        radius(8.0),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    if selected {
        p.rect_stroke(
            rect,
            radius(8.0),
            Stroke::new(1.0, tint(t, 77)),
            StrokeKind::Outside,
        );
    }
    let mut x = rect.left() + 15.0;
    let y = rect.top() + 11.0;
    if selected {
        let c = pos2(x + 7.0, y + 9.75);
        p.circle_filled(c, 7.0, a);
        p.text(
            c,
            egui::Align2::CENTER_CENTER,
            "✓",
            sans(10.0, Weight::Bold),
            t.c.on_accent,
        );
        x += check;
    }
    let lh = lg.size().y;
    p.galley(pos2(x, y), lg, label_color);
    if let Some(dg) = dg {
        p.galley(pos2(rect.left() + 15.0, y + lh + 2.0), dg, t.c.text_dim);
    }
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(p, rect, 8., t);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// `.freeformInput`: one line high; more lines scroll inside it, as a
/// `<textarea rows={1}>` does.
fn text_area(ui: &mut Ui, t: &ThemeTokens, id: Id, value: &mut String, hint: &str) {
    let focused = ui.memory(|m| m.has_focus(id));
    let frame = Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .stroke(Stroke::new(
            1.0,
            if focused { tint(t, 77) } else { t.c.divider },
        ))
        .corner_radius(radius(8.0))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(id.with("lines"))
                .max_height(TEXT_LINE)
                .min_scrolled_height(TEXT_LINE)
                .show(ui, |ui| {
                    // Or one line is as tall as a button, with its text at the top.
                    ui.spacing_mut().interact_size.y = 0.;
                    ui.set_min_height(TEXT_LINE);
                    ui.add_space(2.);
                    ui.visuals_mut().weak_text_color = Some(t.c.text_faint);
                    ui.add(
                        TextEdit::multiline(value)
                            .id(id)
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .desired_width(ui.available_width())
                            .desired_rows(1)
                            .font(sans(13.0, Weight::Regular))
                            .text_color(t.c.text_primary)
                            .hint_text(text_font(
                                hint,
                                sans(13.0, Weight::Regular),
                                t.c.text_faint,
                            )),
                    );
                });
        });
    if focused {
        ui.painter().rect_stroke(
            frame.response.rect,
            radius(8.0),
            Stroke::new(3.0, tint(t, 15)),
            StrokeKind::Outside,
        );
    }
}

/// `line-height: 1.5`, as 2px around the font's own line.
const TEXT_LINE: f32 = 19.5;

/// `.freeformRow`: the textarea and, at its bottom right, an outline button.
/// Returns whether the button was clicked.
#[allow(clippy::too_many_arguments)]
fn freeform_row(
    ui: &mut Ui,
    t: &ThemeTokens,
    editor: Id,
    value: &mut String,
    hint: &str,
    button: Id,
    label: &str,
    enabled: bool,
) -> bool {
    let width = actions::outline_width(ui, label);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        let w = (ui.available_width() - width - 8.).max(36.);
        let area = ui
            .allocate_ui_with_layout(
                vec2(w, actions::HEIGHT),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(w);
                    text_area(ui, t, editor, value, hint);
                },
            )
            .response
            .rect;
        let (space, _) = ui.allocate_exact_size(vec2(width, area.height()), Sense::hover());
        let rect = Rect::from_min_max(
            pos2(space.left(), space.bottom() - actions::HEIGHT),
            space.max,
        );
        actions::outline(ui, t, rect, button, label, enabled)
    })
    .inner
}

/// `.permItem`: a bold mono name and what it is for, on one tinted row.
fn item_row(ui: &mut Ui, t: &ThemeTokens, name: &str, value: &str) {
    Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .corner_radius(radius(4.))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            let mut name = job(name, mono(12., Weight::SemiBold), t.c.text_primary, 0., 0.);
            name.wrap.max_width = (width * 0.4).max(1.);
            let name = ui.fonts_mut(|f| f.layout_job(name));
            let mut value = job(value, sans(12., Weight::Regular), t.c.text_dim, 0., 0.);
            value.wrap.max_width = (width - name.size().x - 6.).max(1.);
            value.wrap.break_anywhere = false;
            let value = ui.fonts_mut(|f| f.layout_job(value));
            let height = name.size().y.max(value.size().y);
            let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Label,
                    true,
                    format!("{} {}", name.text(), value.text()),
                )
            });
            let middle = |g: &egui::Galley, x| pos2(x, rect.center().y - g.size().y * 0.5);
            let at = middle(&value, rect.left() + name.size().x + 6.);
            ui.painter()
                .galley(middle(&name, rect.left()), name, t.c.text_primary);
            ui.painter().galley(at, value, t.c.text_dim);
        });
}

/// `.permissions`: the small caps label over its rows.
fn item_list<'a>(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    items: impl Iterator<Item = (&'a str, &'a str)>,
) {
    let font = sans(11., Weight::SemiBold);
    let title = job(&label.to_uppercase(), font, t.c.text_muted, 0.33, 0.);
    wrapped_job(ui, title);
    ui.add_space(6.);
    for (i, (name, value)) in items.enumerate() {
        if i > 0 {
            ui.add_space(4.);
        }
        item_row(ui, t, name, value);
    }
    ui.add_space(14.);
}

pub(super) fn card(
    ui: &mut Ui,
    t: &ThemeTokens,
    cs: &str,
    p: &PromptInfo,
    review_command: bool,
    form: &mut PromptForm,
) -> Option<Reply> {
    let id = Id::unique(("prompt", cs, &p.tool_use_id));
    ui.push_id(id, |ui| match p.kind {
        PromptKind::Question => question::show(ui, t, id, p, form),
        PromptKind::Plan => plan::show(ui, t, id, cs, p, form),
        PromptKind::Permission => approval::show(ui, t, id, p, review_command, form),
    })
    .inner
}

/// One `AskUserQuestion` question.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub header: Option<String>,
    pub question: String,
    pub options: Vec<(String, Option<String>)>,
    pub multi: bool,
    /// May be skipped: an empty answer is sent for it.
    pub optional: bool,
}

pub fn parse_questions(input: &Value) -> Vec<Question> {
    input
        .get("questions")
        .and_then(Value::as_array)
        .map(|qs| {
            qs.iter()
                .map(|q| Question {
                    header: q
                        .get("header")
                        .and_then(Value::as_str)
                        .filter(|h| !h.is_empty())
                        .map(str::to_string),
                    question: q
                        .get("question")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    options: q
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|os| {
                            os.iter()
                                .filter_map(|o| match o {
                                    Value::String(s) => Some((s.clone(), None)),
                                    _ => Some((
                                        o.get("label")?.as_str()?.to_string(),
                                        o.get("description")
                                            .and_then(Value::as_str)
                                            .filter(|d| !d.is_empty())
                                            .map(str::to_string),
                                    )),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    multi: q
                        .get("multiSelect")
                        .or_else(|| q.get("multi_select"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    optional: q.get("optional").and_then(Value::as_bool) == Some(true),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn permission_title(tool: &str) -> String {
    match tool {
        "Bash" | "CodexCommandApproval" => "Run command".to_string(),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "CodexFileChangeApproval" => {
            "Apply file change".to_string()
        }
        "CodexPermissionsApproval" => "Grant permissions".to_string(),
        "WebFetch" | "WebSearch" => "Use the web".to_string(),
        other => format!("Use {}", permission_tool_label(other)),
    }
}

/// The command / path / payload a tool approval is about.
pub fn permission_preview(tool: &str, input: &Value) -> (String, Option<String>) {
    let s = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_string);
    let title = permission_title(tool);
    let detail = s("command")
        .or_else(|| {
            input.get("command").and_then(Value::as_array).map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
        .or_else(|| s("file_path"))
        .or_else(|| s("path"))
        .or_else(|| s("url"))
        .or_else(|| s("query"))
        .or_else(|| {
            let mut v = input.clone();
            if let Some(o) = v.as_object_mut() {
                o.retain(|k, _| !k.starts_with("codex") && !k.starts_with("acp"));
                if o.is_empty() {
                    return None;
                }
            }
            let mut json = serde_json::to_string_pretty(&v).ok()?;
            if json.len() > 800 {
                let mut end = 800;
                while end > 0 && !json.is_char_boundary(end) {
                    end -= 1;
                }
                json.truncate(end);
                json.push('…');
            }
            Some(json)
        });
    (title, detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn questions_parse_options_descriptions_and_multi_select() {
        let qs = parse_questions(&json!({"questions": [
            {"header": "DB", "question": "Which db?", "multiSelect": true,
             "options": [{"label": "Postgres", "description": "Relational"}, {"label": "Redis"}]},
            {"question": "Go?", "options": ["yes", "no"]}
        ]}));
        assert_eq!(qs.len(), 2);
        assert!(qs[0].multi && !qs[1].multi);
        assert_eq!(qs[0].options[0].1.as_deref(), Some("Relational"));
        assert_eq!(qs[1].options[1].0, "no");
        assert_eq!(qs[0].header.as_deref(), Some("DB"));
    }

    #[test]
    fn answers_need_every_question_and_join_multi_picks() {
        let qs = parse_questions(&json!({"questions": [
            {"question": "Which?", "multiSelect": true, "options": [{"label": "a"}, {"label": "b"}]},
            {"question": "Why?", "options": [{"label": "x"}]}
        ]}));
        let mut f = PromptForm::default();
        f.selected.insert(0, vec![1, 0]);
        assert!(collect_answers(&qs, &f).is_none());
        f.other.insert(1, "  because ".into());
        let a = collect_answers(&qs, &f).unwrap();
        assert_eq!(a["Which?"], "b, a");
        assert_eq!(a["Why?"], "because");
    }

    #[test]
    fn permission_previews_show_the_command_or_path() {
        let (t, d) = permission_preview("Bash", &json!({"command": "rm -rf build"}));
        assert_eq!(t, "Run command");
        assert_eq!(d.as_deref(), Some("rm -rf build"));
        let (t, d) = permission_preview("Write", &json!({"file_path": "/a/b.rs", "content": "x"}));
        assert_eq!(t, "Apply file change");
        assert_eq!(d.as_deref(), Some("/a/b.rs"));
        let (_, d) = permission_preview(
            "CodexCommandApproval",
            &json!({"codexMethod": "m", "command": ["git", "push"]}),
        );
        assert_eq!(d.as_deref(), Some("git push"));
        let (_, d) = permission_preview("mcp__x__y", &json!({"codexMethod": "m"}));
        assert!(d.is_none());
    }

    #[test]
    fn permission_preview_truncates_multibyte_json_without_panicking() {
        let big = "日本語絵文字🎉".repeat(80);
        let (_, detail) = permission_preview("mcp__custom__tool", &json!({"payload": big}));
        let detail = detail.expect("truncated preview");
        assert!(detail.ends_with('…'));
        assert!(detail.len() <= 804);
    }
}
