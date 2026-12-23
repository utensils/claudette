//! Lay out and paint one paragraph's worth of inline text.
use super::links::{self, Links};
use super::{Image, Ink, Inline, Marks, Span, images, with_alpha};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::blocks::BlockHost;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Color32, CornerRadius, Galley, Rect, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use std::ops::Range;

/// How the surrounding element draws its text.
#[derive(Clone)]
pub(super) struct Look {
    pub size: f32,
    pub line_height: f32,
    pub color: Color32,
    pub weight: Weight,
    pub italic: bool,
    pub upper: bool,
    /// `letter-spacing`, in em.
    pub spacing: f32,
    pub align: Align,
    pub code: Code,
}

/// Inline `code`.
#[derive(Clone, Copy)]
pub(super) struct Code {
    pub fill: Color32,
    pub color: Color32,
    pub scale: f32,
    pub pad: f32,
}

impl Code {
    pub fn new(t: &ThemeTokens) -> Self {
        Self {
            fill: with_alpha(t.c.accent_primary, 0.08),
            color: t.c.accent_dim,
            scale: 0.88,
            pad: 6.0,
        }
    }
}

/// A filled box behind part of the text.
pub(super) struct Boxed {
    text: Range<usize>,
    fill: Color32,
    line: Color32,
    pad: f32,
    height: f32,
}

#[derive(Default)]
pub(super) struct Line {
    pub job: LayoutJob,
    pub links: Links,
    pub boxes: Vec<Boxed>,
}

pub(super) enum Piece<'a> {
    Line(Line),
    Images(Vec<&'a Image>),
}

fn format(t: &ThemeTokens, look: &Look, span: &Span) -> TextFormat {
    let m: Marks = span.marks;
    let weight = if m.strong && look.weight != Weight::Bold {
        Weight::SemiBold
    } else {
        look.weight
    };
    let mut size = look.size;
    if m.raised.is_some() {
        size *= 0.83;
    }
    if m.icon {
        // The fallback font's star is small.
        size = if span.text.starts_with('★') {
            22.0
        } else {
            15.0
        };
    }
    let mut color = match m.ink {
        Ink::Base => look.color,
        Ink::Primary => t.c.text_primary,
        Ink::Muted => t.c.text_muted,
        Ink::Link => t.c.accent_primary,
    };
    let font = if m.code {
        color = look.code.color;
        mono(size * look.code.scale, Weight::Regular)
    } else if m.key {
        color = t.c.text_muted;
        mono(11.0, Weight::Regular)
    } else {
        sans(size, weight)
    };
    TextFormat {
        extra_letter_spacing: if m.code || m.key {
            0.0
        } else {
            size * look.spacing
        },
        font_id: font,
        color,
        // A shorter line inside the row can move up or down in it.
        line_height: Some(if m.raised.is_some() {
            (look.line_height - 6.0).max(size)
        } else {
            look.line_height
        }),
        italics: look.italic || m.em,
        valign: match m.raised {
            Some(true) => Align::Min,
            Some(false) => Align::Max,
            None => Align::Center,
        },
        strikethrough: if m.strike {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        underline: if m.under {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        ..Default::default()
    }
}

/// `text` cut into lines of text and rows of images.
pub(super) fn layout<'a>(
    host: Option<&BlockHost>,
    text: &'a [Inline],
    t: &ThemeTokens,
    look: &Look,
    local: bool,
) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut line = Line::default();
    // Room after a code box, before whatever follows it.
    let mut gap = 0.0;
    for inline in text {
        let span = match inline {
            Inline::Text(span) => span,
            Inline::Break => {
                if !line.job.text.is_empty() {
                    let plain = Span::default();
                    line.job.append("\n", 0.0, format(t, look, &plain));
                }
                gap = 0.0;
                continue;
            }
            Inline::Image(image) => {
                if !images::drawable(image, local) {
                    let alt = Span {
                        text: image.alt.clone(),
                        marks: Marks {
                            ink: if image.link.is_some() {
                                Ink::Link
                            } else {
                                Ink::Muted
                            },
                            ..Default::default()
                        },
                        link: image.link.clone(),
                    };
                    append(&mut line, host, &alt, t, look, &mut gap);
                    continue;
                }
                if !line.job.text.trim().is_empty() {
                    out.push(Piece::Line(std::mem::take(&mut line)));
                }
                line = Line::default();
                gap = 0.0;
                match out.last_mut() {
                    Some(Piece::Images(row)) => row.push(image),
                    _ => out.push(Piece::Images(vec![image])),
                }
                continue;
            }
        };
        append(&mut line, host, span, t, look, &mut gap);
    }
    if !line.job.text.trim().is_empty() {
        out.push(Piece::Line(line));
    }
    out
}

fn append(
    line: &mut Line,
    host: Option<&BlockHost>,
    span: &Span,
    t: &ThemeTokens,
    look: &Look,
    gap: &mut f32,
) {
    let upper;
    let text = if look.upper && !span.marks.code {
        upper = span.text.to_uppercase();
        &upper
    } else {
        &span.text
    };
    if text.is_empty() {
        return;
    }
    let mut f = format(t, look, span);
    let (from, section) = (line.job.text.len(), line.job.sections.len());
    let boxed = span.marks.code || span.marks.key;
    let pad = if boxed { look.code.pad } else { 0.0 };
    let lead = std::mem::replace(gap, pad) + pad;
    if let Some(url) = &span.link {
        let dest = links::destination(host, url);
        if dest.is_some() {
            f.underline = Stroke::new(1.0, with_alpha(t.c.accent_primary, 0.25));
        } else if span.marks.ink == Ink::Link {
            f.color = look.color;
        }
        line.job.append(text, lead, f.clone());
        if let Some(dest) = dest {
            line.links.push((from..line.job.text.len(), dest));
        }
    } else {
        let ink = if span.marks.code {
            f.color
        } else {
            t.c.text_primary
        };
        let look = links::Look {
            color: ink,
            line: with_alpha(t.c.accent_primary, 0.35),
            mono: true,
            whole: span.marks.code,
        };
        links::append(&mut line.job, &mut line.links, host, text, f.clone(), &look);
        if lead > 0.0
            && let Some(s) = line.job.sections.get_mut(section)
        {
            s.leading_space = lead;
        }
    }
    if boxed {
        line.boxes.push(Boxed {
            text: from..line.job.text.len(),
            fill: if span.marks.key {
                t.c.sidebar_bg
            } else {
                look.code.fill
            },
            line: if span.marks.key {
                t.c.sidebar_border
            } else {
                Color32::TRANSPARENT
            },
            pad: look.code.pad,
            height: f.font_id.size * 1.32 + 2.0,
        });
    }
}

/// The part of each row that holds the characters in `chars`.
fn rows(g: &Galley, chars: Range<usize>) -> Vec<Rect> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, row) in g.rows.iter().enumerate() {
        let end = start + row.glyphs.len();
        let (a, b) = (chars.start.max(start), chars.end.min(end));
        if a < b {
            let y = row.rect().y_range();
            let mut spans = crate::ui::bidi::spans(g, i, a - start, b - start);
            if let [x] = &mut spans[..] {
                // Not the space before what follows.
                let last = row.pos.x + row.glyphs[b - start - 1].max_x();
                x.max = x.max.min(last.max(x.min));
            }
            out.extend(spans.into_iter().map(|x| Rect::from_x_y_ranges(x, y)));
        }
        start += row.char_count_including_newline().0;
    }
    out
}

/// Paint the boxes of a line laid out as `g` at `origin`.
pub(super) fn boxes(boxes: &[Boxed], g: &Galley, origin: egui::Pos2) -> Shape {
    let mut out = Vec::new();
    for b in boxes {
        let count = |to: usize| g.text()[..to].chars().count();
        let from = count(b.text.start);
        let len = g.text()[b.text.clone()].chars().count();
        for r in rows(g, from..from + len) {
            let mid = origin.y + r.center().y;
            let r = Rect::from_min_max(
                pos2(origin.x + r.left() - b.pad, mid - b.height * 0.5),
                pos2(origin.x + r.right() + b.pad, mid + b.height * 0.5),
            );
            out.push(Shape::Rect(egui::epaint::RectShape::new(
                r,
                CornerRadius::same(4),
                b.fill,
                Stroke::new(1.0, b.line),
                StrokeKind::Inside,
            )));
        }
    }
    Shape::Vec(out)
}

/// Draws an image from the workspace, or returns false.
pub type Pictures<'a> = &'a mut dyn FnMut(&mut Ui, &Image) -> bool;

/// Paint `text`, wrapped to the width there is. `image` may draw an image the
/// renderer cannot find on its own. `task` leads with a checkbox.
pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    text: &[Inline],
    look: &Look,
    task: Option<bool>,
    mut image: Option<Pictures>,
) {
    let host = crate::ui::blocks::current_host(ui.ctx());
    let mut pieces = layout(host.as_ref(), text, t, look, image.is_some());
    if let Some(done) = task {
        let at = ui.cursor().min;
        let size = 12.0;
        let r = Rect::from_min_size(
            pos2(at.x, at.y + (look.line_height - size) * 0.5),
            vec2(size, size),
        );
        checkbox(ui, t, r, done);
        if let Some(Piece::Line(line)) = pieces.first_mut()
            && let Some(first) = line.job.sections.first_mut()
        {
            first.leading_space += 16.0;
        }
        if pieces.is_empty() {
            ui.allocate_exact_size(vec2(size, look.line_height), egui::Sense::hover());
        }
    }
    for piece in pieces {
        match piece {
            Piece::Line(mut line) => {
                line.job.halign = look.align;
                line.job.wrap.max_width = ui.available_width();
                if look.align == Align::Min {
                    links::show(ui, line, host.as_ref());
                } else {
                    let layout = egui::Layout::top_down(look.align);
                    ui.with_layout(layout, |ui| links::show(ui, line, host.as_ref()));
                }
            }
            Piece::Images(row) => {
                let layout = egui::Layout::left_to_right(Align::Max).with_main_wrap(true);
                let mut draw = |ui: &mut Ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for i in &row {
                        let was = ui.min_rect();
                        if !images::show(ui, t, i)
                            && !image.as_mut().is_some_and(|draw| draw(ui, i))
                        {
                            ui.colored_label(t.c.text_muted, &i.alt);
                        }
                        if let Some(url) = &i.link {
                            open_on_click(ui, was, url, host.as_ref());
                        }
                    }
                };
                match row.as_slice() {
                    [_] if look.align == Align::Min => draw(ui),
                    [_] => {
                        ui.with_layout(egui::Layout::top_down(look.align), draw);
                    }
                    _ => {
                        ui.with_layout(layout, draw);
                    }
                }
            }
        }
    }
}

/// A linked picture opens its link.
fn open_on_click(ui: &mut Ui, was: Rect, url: &str, host: Option<&BlockHost>) {
    let now = ui.min_rect();
    let r = Rect::from_min_max(pos2(was.left(), was.bottom()), now.max);
    let r = if r.is_positive() { r } else { now };
    let id = ui
        .scope_id()
        .with(("image-link", url, r.min.x as i32, r.min.y as i32));
    let resp = ui
        .interact(r, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(url);
    if resp.clicked()
        && let Some(dest) = links::destination(host, url)
    {
        dest.open(ui, host);
    }
}

fn checkbox(ui: &Ui, t: &ThemeTokens, r: Rect, done: bool) {
    let p = ui.painter();
    if done {
        p.rect_filled(r, 3.0, t.c.hover_bg);
        let at = |x: f32, y: f32| r.min + vec2(x, y) * r.width() / 12.0;
        p.add(Shape::line(
            vec![at(3.0, 6.2), at(5.2, 8.6), at(9.0, 3.6)],
            Stroke::new(1.6, t.c.text_muted),
        ));
    } else {
        p.rect(
            r,
            3.0,
            t.c.hover_bg_subtle,
            Stroke::new(1.0, t.c.text_dim),
            StrokeKind::Inside,
        );
    }
}
