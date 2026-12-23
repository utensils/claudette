//! Fenced code: highlighted, copyable, and folded in chat
//! when it is long.
use super::with_alpha;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::syntax::{self, Flavor, Lang, LineState, highlight_line};
use crate::ui::{icons, text_search};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Frame, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

/// Number of lines above which fenced code collapses.
const CODE_COLLAPSE_LINES: usize = 15;
/// Height above which fewer lines collapse too, because they are long.
const CODE_COLLAPSE_HEIGHT: f32 = 340.0;
/// `max-height` of a collapsed block, without its bar.
const COLLAPSED_HEIGHT: f32 = 184.0;

/// A fenced code block: `--chat-input-bg`, 1px divider, 2px accent top,
/// radius 8, 14×16 padding, mono 0.88em/1.5, hover Copy, collapsible.
pub fn code_block(
    ui: &mut Ui,
    t: &ThemeTokens,
    lang: &str,
    code: &str,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
) {
    ui.add_space(12.0);
    let look = Look {
        fill: t.c.chat_input_bg,
        pad: vec2(16.0, 14.0),
        size: 13.0 * 0.88,
        collapse: true,
    };
    show(ui, t, lang, code, &look, id_salt);
    ui.add_space(12.0);
}

/// `.fade`: the last 48pt of a folded block run into its background.
fn fade(ui: &Ui, rect: Rect, fill: Color32) {
    let area = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 48.0), rect.max);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(area.left_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(area.right_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(area.left_bottom(), fill);
    mesh.colored_vertex(area.right_bottom(), fill);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    ui.painter().add(mesh);
}

pub(super) struct Look {
    pub fill: Color32,
    pub pad: Vec2,
    pub size: f32,
    /// Long code folds (`collapsibleCodeBlocks`).
    pub collapse: bool,
}

/// `lines` in the colours of `lang`.
fn coloured(t: &ThemeTokens, lang: Lang, lines: &[&str], font: &FontId, height: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut state = LineState::default();
    for (n, line) in lines.iter().enumerate() {
        for (kind, s) in highlight_line(line, lang, &mut state) {
            job.append(
                &s,
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: syntax::style(kind, lang, Flavor::Markdown, t).color,
                    line_height: Some(height),
                    ..Default::default()
                },
            );
        }
        if n + 1 < lines.len() {
            job.append(
                "\n",
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    line_height: Some(height),
                    ..Default::default()
                },
            );
        }
    }
    job
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    lang: &str,
    code: &str,
    look: &Look,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
) {
    let id = ui.make_persistent_id(("code", id_salt));
    let lines: Vec<&str> = code.lines().collect();
    let by_lines = look.collapse && lines.len() > CODE_COLLAPSE_LINES;
    let reveal = look.collapse && text_search::reveal(code);
    let mut expanded = reveal || ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let shown = if by_lines && !expanded {
        // One more than the fold shows.
        11
    } else {
        lines.len()
    };
    // The code node inherits 0.88em inside the 13px pre, at 1.5 line height.
    let font = mono(look.size, Weight::Regular);
    let lh = look.size * 1.5;
    let syn = Lang::from_hint(lang);
    let width = ui.available_width();
    let inner = width - look.pad.x * 2.0 - 2.0;
    let make = || {
        let mut job = coloured(t, syn, &lines[..shown], &font, lh);
        job.wrap.max_width = inner;
        job
    };
    let mut active = None;
    // A search marks its hits in the text, and a plugin's grammar can change.
    let galley = if text_search::active() || matches!(syn, Lang::Plugin(_)) {
        let mut job = make();
        active = text_search::mark(&mut job);
        ui.fonts_mut(|f| f.layout_job(job))
    } else {
        let sizes = [look.size.to_bits(), inner.to_bits()];
        // Only what shows: more lines arriving under the fold change nothing.
        let key = (
            "code",
            &lines[..shown],
            syn,
            &font,
            sizes,
            syntax::palette(t),
        );
        ui.fonts_mut(|f| f.layout_keyed(key, make))
    };
    // Few but long lines fold as well.
    let collapsible =
        by_lines || look.collapse && galley.size().y + look.pad.y * 2.0 > CODE_COLLAPSE_HEIGHT;
    let folded = collapsible && !expanded;
    let bottom_r = if collapsible { 0 } else { 8 };
    let frame = Frame::NONE
        .fill(look.fill)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(egui::CornerRadius {
            nw: 8,
            ne: 8,
            sw: bottom_r,
            se: bottom_r,
        })
        .inner_margin(Margin {
            // The top border is 2pt.
            top: look.pad.y as i8 + 1,
            ..Margin::symmetric(look.pad.x as i8, look.pad.y as i8)
        });
    // A selectable label: drag to select, then the usual Copy.
    let text = |ui: &mut Ui| {
        let label = egui::Label::new(galley.clone()).selectable(true);
        let r = ui.add(label).rect;
        text_search::locate(active, &galley, r.top());
    };
    let resp = frame
        .show(ui, |ui| {
            ui.set_width(inner);
            if !folded {
                return text(ui);
            }
            let start = ui.cursor().min;
            let around = 3.0 + look.pad.y * 2.0;
            ui.allocate_space(vec2(inner, COLLAPSED_HEIGHT - around));
            let edge = start.y + COLLAPSED_HEIGHT - around + look.pad.y;
            let room = Rect::from_min_size(start, vec2(inner, galley.size().y));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room));
            let mut clip = ui.clip_rect();
            clip.max.y = clip.max.y.min(edge);
            child.set_clip_rect(clip);
            text(&mut child);
        })
        .response;
    let rect = resp.rect;
    if folded {
        fade(ui, rect.shrink2(vec2(1.0, 0.0)), look.fill);
    }
    // 2px accent top border (rgba(accent, 0.2)).
    ui.painter().hline(
        (rect.left() + 8.0)..=(rect.right() - 8.0),
        rect.top() + 1.0,
        Stroke::new(2.0, with_alpha(t.c.accent_primary, 0.2)),
    );
    super::copy::button(ui, t, rect, id.with("copy"), folded, || code.to_string());
    if collapsible {
        let bar_h = 30.0;
        let (bar, bar_resp) = ui.allocate_exact_size(vec2(width, bar_h), Sense::click());
        let hovered = bar_resp.hovered();
        ui.painter().rect(
            bar,
            egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: 8,
                se: 8,
            },
            if hovered {
                t.c.hover_bg
            } else {
                t.c.chat_input_bg
            },
            Stroke::new(1.0, t.c.divider),
            StrokeKind::Inside,
        );
        let (label, glyph) = if expanded {
            ("code_block_collapse", "chevron-up")
        } else {
            ("code_block_expand", "chevron-down")
        };
        let fg = if hovered {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        let p = ui.painter();
        let label = p.layout_no_wrap(tr("chat", label).to_owned(), sans(12.0, Weight::Medium), fg);
        let count = by_lines.then(|| {
            let text = tf("chat", "code_block_lines", &[("count", &lines.len())]);
            p.layout_no_wrap(text, mono(11.0, Weight::Medium), t.c.text_dim)
        });
        let extra = count.as_ref().map_or(0.0, |g| 8.0 + g.size().x);
        let c = bar.center();
        let mut x = c.x - (14.0 + 8.0 + label.size().x + extra) / 2.0;
        let at = Rect::from_center_size(pos2(x + 7.0, c.y), vec2(14.0, 14.0));
        icons::paint(p, at, glyph, fg);
        x += 22.0;
        let w = label.size().x;
        p.galley(pos2(x, c.y - label.size().y / 2.0), label, fg);
        if let Some(count) = count {
            let at = pos2(x + w + 8.0, c.y - count.size().y / 2.0);
            p.galley(at, count, t.c.text_dim);
        }
        if bar_resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && !reveal
        {
            expanded = !expanded;
            ui.data_mut(|d| d.insert_temp(id, expanded));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_folds_past_fifteen_lines_or_a_screenful_of_wrapped_ones() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let folds = |code: &str| {
            let mut stage = crate::ui::testing::Stage::new(400., 2000.);
            stage.frame(vec![], Default::default(), |ui| {
                code_block(ui, &t, "", code, "fold")
            });
            stage.has(tr("chat", "code_block_expand"))
        };
        let lines = |n: usize| vec!["a line"; n].join("\n");
        assert!(!folds(&lines(15)));
        assert!(folds(&lines(16)));
        assert!(!folds(&"word ".repeat(60)));
        assert!(folds(&"word ".repeat(400)));
    }

    #[test]
    fn text_in_a_code_block_can_be_selected_and_copied() {
        let ctx = egui::Context::default();
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let frame = |events| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 300.))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| code_block(ui, &t, "", "alpha beta", "sel"));
            out.textures_delta.clear();
            out
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let start = frame(vec![])
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(text) if text.galley.text() == "alpha beta" => {
                    Some(text.pos + vec2(1., 4.))
                }
                _ => None,
            })
            .expect("the code is drawn as text");
        let end = start + vec2(300., 0.);
        frame(vec![egui::Event::PointerMoved(start)]);
        frame(vec![button(start, true)]);
        frame(vec![egui::Event::PointerMoved(end)]);
        frame(vec![button(end, false)]);
        let out = frame(vec![egui::Event::Copy]);
        assert!(out.platform_output.commands.iter().any(|c| matches!(
            c,
            egui::OutputCommand::CopyText(text) if text == "alpha beta"
        )));
    }
}
