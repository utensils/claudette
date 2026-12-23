//! Markdown for assistant prose and previews:
//! [`parse`] turns the source into blocks, and this draws them with the
//! chat message typography and the surface around it.

mod autolink;
mod callouts;
mod code;
pub mod copy;
mod diagram;
mod html;
mod images;
mod inline;
mod links;
mod parse;
mod table;
mod ultrathink;

use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Color32, CornerRadius, Frame, Margin, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::hash::Hash;
use std::sync::Arc;

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::{self, radius};

pub use code::code_block;
pub use images::fit;
use inline::{Code, Line, Look, Pictures, Piece};
pub use parse::{Inlines, parse_blocks, parse_inline};

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading {
        level: u8,
        text: Inlines,
    },
    Paragraph(Inlines),
    /// Text outside any paragraph, such as a tight list item's.
    Text(Inlines),
    List {
        /// The first number of an ordered list.
        start: Option<u64>,
        items: Vec<Item>,
    },
    Quote(Vec<Block>),
    Code {
        lang: String,
        code: String,
    },
    Rule,
    Table(Table),
    /// `★ Insight ─────`
    Callout(Vec<Block>),
    CalloutHead(Inlines),
    CalloutRule,
    /// `<p align="center">`
    Aligned(Align, Vec<Block>),
    Details {
        summary: Inlines,
        open: bool,
        body: Vec<Block>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// A checkbox, and whether it is ticked.
    pub task: Option<bool>,
    pub body: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub align: Vec<Align>,
    pub header: Vec<Inlines>,
    pub rows: Vec<Vec<Inlines>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(Span),
    Break,
    Image(Image),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub marks: Marks,
    pub link: Option<Arc<str>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    pub strong: bool,
    pub em: bool,
    pub strike: bool,
    pub under: bool,
    pub code: bool,
    pub key: bool,
    pub icon: bool,
    /// Superscript (true) or subscript.
    pub raised: Option<bool>,
    pub ink: Ink,
}

/// The innermost element that sets a colour wins, as in CSS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ink {
    #[default]
    Base,
    Primary,
    Muted,
    Link,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Image {
    pub alt: String,
    pub url: String,
    pub link: Option<Arc<str>>,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// Which surface surrounds the text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Surface {
    /// Chat and the file viewer: message styling alone.
    #[default]
    Body,
    /// The diff viewer's preview.
    Diff,
    /// The plan approval card.
    Plan,
}

/// Typography for one rendered surface.
#[derive(Clone)]
pub struct Style {
    pub size: f32,
    pub line_height: f32,
    pub color: Color32,
    pub surface: Surface,
    /// Long code folds.
    pub collapse: bool,
}

impl Style {
    /// Chat: 14px / 1.7, `--text-primary`.
    pub fn chat(t: &ThemeTokens) -> Self {
        Self {
            size: 14.0,
            line_height: 14.0 * 1.7,
            color: t.c.text_primary,
            surface: Surface::Body,
            collapse: true,
        }
    }

    /// A file's rendered view: 14px / 1.65, code never folds.
    pub fn preview(t: &ThemeTokens, surface: Surface) -> Self {
        Self {
            line_height: 14.0 * 1.65,
            surface,
            collapse: false,
            ..Self::chat(t)
        }
    }

    /// Plan card: 13px / 1.6.
    pub fn plan(t: &ThemeTokens) -> Self {
        Self {
            size: 13.0,
            line_height: 13.0 * 1.6,
            surface: Surface::Plan,
            collapse: false,
            ..Self::chat(t)
        }
    }
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0).round() as u8)
}

/// Link workspace paths without interpreting emphasis, code or HTML.
pub fn plain_text(ui: &mut Ui, t: &ThemeTokens, src: &str) {
    let host = crate::ui::blocks::current_host(ui.ctx());
    let mut job = LayoutJob::default();
    let mut targets = Vec::new();
    let look = links::Look {
        color: t.c.accent_primary,
        line: t.c.accent_primary.gamma_multiply(0.32),
        mono: false,
        whole: false,
    };
    links::append(
        &mut job,
        &mut targets,
        host.as_ref(),
        src,
        TextFormat {
            font_id: sans(13., Weight::Regular),
            color: t.c.text_muted,
            line_height: Some(13. * 1.55),
            valign: Align::Center,
            ..Default::default()
        },
        &look,
    );
    let linked: Vec<_> = targets.iter().map(|l| l.0.clone()).collect();
    ultrathink::paint(&mut job, &linked);
    let line = Line {
        job,
        links: targets,
        ..Default::default()
    };
    links::show(ui, line, host.as_ref());
}

/// A centered system notice sized to its text, capped at 80%.
pub fn system_pill(ui: &mut Ui, t: &ThemeTokens, src: &str) {
    let host = crate::ui::blocks::current_host(ui.ctx());
    let look = Look {
        align: Align::Center,
        ..prose(t, t.c.text_primary)
    };
    let text = parse_inline(src);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let bg = ui.painter().add(egui::Shape::Noop);
        ui.add_space(5.);
        let mut rect = Rect::NOTHING;
        for piece in inline::layout(host.as_ref(), &text, t, &look, false) {
            if let Piece::Line(mut line) = piece {
                line.job.halign = Align::Center;
                line.job.wrap.max_width = (ui.available_width() * 0.8 - 28.).max(1.);
                rect = rect.union(links::show(ui, line, host.as_ref()));
            }
        }
        if rect.is_positive() {
            ui.painter().set(
                bg,
                egui::Shape::rect_filled(
                    rect.expand2(vec2(14., 5.)),
                    radius(20.),
                    t.c.chat_system_bg,
                ),
            );
        }
        ui.add_space(5.);
    });
}

/// Restrict markdown link clicks to safe external schemes, blocking
/// `file://`, `smb://`, `javascript:`, or local binary execution.
pub(crate) fn is_safe_markdown_url(url: &str) -> bool {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

/// `p` and `li`: these take the body size and line height directly.
fn prose(t: &ThemeTokens, color: Color32) -> Look {
    Look {
        size: 13.0,
        line_height: 13.0 * 1.55,
        color,
        weight: Weight::Regular,
        italic: false,
        upper: false,
        spacing: 0.0,
        align: Align::Min,
        code: Code::new(t),
    }
}

/// Parse and render markdown. Callers that redraw the same text every
/// frame should cache [`parse_blocks`] and call [`render_blocks`].
pub fn render(
    ui: &mut Ui,
    t: &ThemeTokens,
    src: &str,
    style: &Style,
    id_salt: impl Hash + std::fmt::Debug + Copy,
) {
    render_blocks(ui, t, &parse_blocks(src), style, id_salt);
}

/// Render already-parsed markdown blocks.
pub fn render_blocks(
    ui: &mut Ui,
    t: &ThemeTokens,
    blocks: &[Block],
    style: &Style,
    id_salt: impl Hash + std::fmt::Debug + Copy,
) {
    Renderer::new(t, style, id_salt, None).root(ui, blocks);
}

/// As [`render_blocks`], where `image` draws the workspace's own pictures.
pub fn render_with_images(
    ui: &mut Ui,
    t: &ThemeTokens,
    blocks: &[Block],
    style: &Style,
    id_salt: impl Hash + std::fmt::Debug + Copy,
    mut image: impl FnMut(&mut Ui, &Image) -> bool,
) {
    Renderer::new(t, style, id_salt, Some(&mut image)).root(ui, blocks);
}

#[derive(Clone, Copy, PartialEq)]
enum Inside {
    Root,
    Item,
    Quote,
    Callout,
}

struct Renderer<'a, S> {
    t: &'a ThemeTokens,
    style: &'a Style,
    salt: S,
    image: Option<Pictures<'a>>,
    /// Top-level blocks number themselves; nested ones count on from here.
    index: usize,
    look: Look,
    inside: Inside,
    lists: usize,
}

impl<'a, S: Hash + std::fmt::Debug + Copy> Renderer<'a, S> {
    fn new(t: &'a ThemeTokens, style: &'a Style, salt: S, image: Option<Pictures<'a>>) -> Self {
        let mut look = prose(t, style.color);
        if style.surface == Surface::Plan {
            look.code.fill = t.c.hover_bg;
            look.code.scale = 0.9;
            look.code.pad = 0.4 * 13.0 * 0.9;
        }
        Self {
            t,
            style,
            salt,
            image,
            index: 0,
            look,
            inside: Inside::Root,
            lists: 0,
        }
    }

    fn root(mut self, ui: &mut Ui, blocks: &[Block]) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut previous = 0.0_f32;
        for (i, block) in blocks.iter().enumerate() {
            let (top, bottom) = self.margins(block, i == 0, i + 1 == blocks.len());
            if i > 0 {
                ui.add_space(top.max(previous));
            }
            previous = bottom;
            self.index = i;
            self.block(ui, block, (self.salt, i));
        }
    }

    /// Blocks inside another one. Returns the space left to its bottom edge.
    fn children(&mut self, ui: &mut Ui, blocks: &[Block], collapse: bool) -> f32 {
        let mut previous = 0.0_f32;
        for (i, block) in blocks.iter().enumerate() {
            let (top, bottom) = self.margins(block, i == 0, i + 1 == blocks.len());
            if i > 0 || !collapse {
                ui.add_space(top.max(previous));
            }
            previous = bottom;
            self.nested(ui, block);
        }
        previous
    }

    fn nested(&mut self, ui: &mut Ui, block: &Block) {
        self.index += 4096;
        self.block(ui, block, (self.salt, self.index));
    }

    /// Within `inside`, then back.
    fn within<R>(&mut self, inside: Inside, look: Look, draw: impl FnOnce(&mut Self) -> R) -> R {
        let was = (
            std::mem::replace(&mut self.inside, inside),
            std::mem::replace(&mut self.look, look),
        );
        let out = draw(self);
        (self.inside, self.look) = was;
        out
    }

    /// The margins outside a block, with those of its first and last child
    /// where nothing separates them.
    fn margins(&self, block: &Block, first: bool, last: bool) -> (f32, f32) {
        let surface = self.style.surface;
        let of = |body: (f32, f32), diff: (f32, f32), plan: (f32, f32)| match surface {
            Surface::Body => body,
            Surface::Diff => diff,
            Surface::Plan => plan,
        };
        match block {
            Block::Heading { level, .. } => {
                let size = self.heading(*level).size;
                let body = match level {
                    1 => (20., 10.),
                    2 => (18., 8.),
                    3 => (14., 6.),
                    _ => (12., 4.),
                };
                of(body, (size * 1.6, size * 0.5), (size, size * 0.5))
            }
            Block::Paragraph(_) => {
                let edge = |end: bool| if end { 0. } else { 6. };
                let body = match self.inside {
                    Inside::Quote => (2., 2.),
                    Inside::Callout => (4., 4.),
                    _ => (edge(first), edge(last)),
                };
                of(body, (0., 13.), (7.8, 7.8))
            }
            Block::Text(_) => (0., 0.),
            Block::List { items, .. } => {
                let (top, bottom) = of((8., 8.), (0., 14.), (6.5, 6.5));
                let edge = |item: Option<&Item>, end: usize| {
                    item.map_or(0., |i| {
                        [self.item_margins(i).0, self.item_margins(i).1][end]
                    })
                };
                (
                    top.max(edge(items.first(), 0)),
                    bottom.max(edge(items.last(), 1)),
                )
            }
            Block::Quote(_) => of((10., 10.), (0., 14.), (10., 10.)),
            Block::Code { lang, .. } if lang == diagram::LANG => (16., 16.),
            Block::Code { .. } => of((12., 12.), (0., 13.), (7.8, 7.8)),
            Block::Table(_) => of((12., 12.), (12., 15.6), (12., 12.)),
            Block::Rule => of((16., 16.), (21., 21.), (13., 13.)),
            Block::Callout(_) => of((16., 16.), (16., 16.), (12., 12.)),
            Block::CalloutHead(_) if self.inside == Inside::Callout => (0., 10.),
            Block::CalloutHead(_) => of((16., 8.), (16., 8.), (12., 8.)),
            Block::CalloutRule => of((8., 16.), (8., 16.), (8., 12.)),
            Block::Aligned(_, blocks) => (
                blocks
                    .first()
                    .map_or(0., |b| self.margins(b, true, false).0),
                blocks.last().map_or(0., |b| self.margins(b, false, true).1),
            ),
            Block::Details { .. } => (0., 0.),
        }
    }

    fn item_margins(&self, item: &Item) -> (f32, f32) {
        let (top, bottom): (f32, f32) = match self.style.surface {
            Surface::Body => (3., 3.),
            Surface::Diff | Surface::Plan => (3.25, 3.25),
        };
        let first = item
            .body
            .first()
            .map_or(0., |b| self.margins(b, true, false).0);
        let last = item
            .body
            .last()
            .map_or(0., |b| self.margins(b, false, true).1);
        (top.max(first), bottom.max(last))
    }

    fn heading(&self, level: u8) -> Look {
        let (t, style) = (self.t, self.style);
        let c = &t.c;
        let plan = style.surface == Surface::Plan;
        let (scale, weight, color, line, spacing) = match level {
            1 => (1.5, Weight::Bold, c.text_primary, 1.25, -0.02),
            2 => (1.25, Weight::Bold, c.text_primary, 1.25, -0.015),
            3 => (1.1, Weight::SemiBold, c.accent_primary, 1.4, -0.01),
            4 => (1.0, Weight::SemiBold, c.text_muted, 1.4, 0.03),
            _ => (
                1.0,
                Weight::SemiBold,
                c.text_muted,
                style.line_height / style.size,
                0.03,
            ),
        };
        let scale = match level {
            1 if plan => 1.3,
            2 if plan => 1.15,
            3 if plan => 1.05,
            4 if plan => 0.95,
            _ => scale,
        };
        let set = plan && level <= 4;
        let size = style.size * scale;
        let line = if style.surface == Surface::Diff {
            1.25
        } else {
            line
        };
        Look {
            size,
            line_height: size * line,
            color: if set { c.text_primary } else { color },
            weight: if set { Weight::SemiBold } else { weight },
            upper: level >= 4,
            spacing,
            ..self.look.clone()
        }
    }

    fn text(&mut self, ui: &mut Ui, text: &[Inline], look: &Look, task: Option<bool>) {
        let image = self.image.as_mut().map(|f| &mut **f as Pictures);
        inline::show(ui, self.t, text, look, task, image);
    }

    fn block(&mut self, ui: &mut Ui, block: &Block, id: (S, usize)) {
        let t = self.t;
        match block {
            Block::Paragraph(text) => {
                let look = self.look.clone();
                self.text(ui, text, &look, None);
            }
            Block::Text(text) => {
                let look = self.loose();
                self.text(ui, text, &look, None);
            }
            Block::Heading { level, text } => self.head(ui, *level, text),
            Block::List { start, items } => self.list(ui, *start, items),
            Block::Quote(blocks) => self.quote(ui, blocks),
            Block::Code { lang, code } => {
                // A fence tagged with a block kind draws as a rich block
                // where a block host is installed (the transcript).
                let drawn = crate::ui::blocks::fence(ui, t, lang, code, id)
                    || (lang == diagram::LANG && diagram::show(ui, t, code));
                if !drawn {
                    let plan = self.style.surface == Surface::Plan;
                    let look = code::Look {
                        fill: if plan {
                            t.c.overlay_bg
                        } else {
                            t.c.chat_input_bg
                        },
                        pad: if plan { vec2(12., 8.) } else { vec2(16., 14.) },
                        size: if plan { 12.0 } else { 13.0 * 0.88 },
                        collapse: self.style.collapse,
                    };
                    code::show(ui, t, lang, code, &look, id);
                }
            }
            Block::Rule => {
                let color = match self.style.surface {
                    Surface::Body => t.c.accent_bg_strong,
                    Surface::Diff | Surface::Plan => t.c.divider,
                };
                primitives::divider(ui, color);
            }
            Block::Table(table) => {
                let look = Look {
                    size: 13.0,
                    line_height: 13.0 * self.style.line_height / self.style.size,
                    ..self.look.clone()
                };
                table::show(ui, t, table, &look, self.style.surface, &mut self.image);
            }
            Block::Callout(blocks) => self.callout(ui, blocks),
            Block::CalloutHead(text) => {
                let look = Look {
                    size: 12.0,
                    line_height: 15.0 * self.style.line_height / self.style.size,
                    color: t.c.accent_primary,
                    weight: Weight::Bold,
                    upper: true,
                    spacing: 0.05,
                    ..self.look.clone()
                };
                self.text(ui, text, &look, None);
                ui.add_space(if self.inside == Inside::Callout {
                    8.
                } else {
                    6.
                });
                primitives::divider(ui, with_alpha(t.c.accent_primary, 0.2));
            }
            Block::CalloutRule => primitives::divider(ui, with_alpha(t.c.accent_primary, 0.15)),
            Block::Aligned(align, blocks) => {
                let look = Look {
                    align: *align,
                    ..self.look.clone()
                };
                self.within(self.inside, look, |r| r.children(ui, blocks, true));
            }
            Block::Details {
                summary,
                open,
                body,
            } => self.details(ui, summary, *open, body, id),
        }
    }

    /// Text that is in no `p` or `li` keeps the surface's own size.
    fn loose(&self) -> Look {
        if self.inside == Inside::Item {
            return self.look.clone();
        }
        Look {
            size: self.style.size,
            line_height: self.style.line_height,
            ..self.look.clone()
        }
    }

    fn head(&mut self, ui: &mut Ui, level: u8, text: &[Inline]) {
        let look = self.heading(level);
        self.text(ui, text, &look, None);
        let t = self.t;
        let rule = match (self.style.surface, level) {
            (Surface::Diff, 1) => Some((look.size * 0.3, t.c.divider)),
            (Surface::Diff, 2) => Some((look.size * 0.25, t.c.divider)),
            (_, 1) => Some((6.0, with_alpha(t.c.accent_primary, 0.15))),
            _ => None,
        };
        if let Some((gap, color)) = rule {
            ui.add_space(gap);
            primitives::divider(ui, color);
        }
    }

    fn list(&mut self, ui: &mut Ui, start: Option<u64>, items: &[Item]) {
        let t = self.t;
        let nested = self.lists > 0;
        let mut previous = 0.0_f32;
        for (n, item) in items.iter().enumerate() {
            let (top, bottom) = self.item_margins(item);
            if n > 0 {
                ui.add_space(top.max(previous));
            }
            previous = bottom;
            let at = ui.cursor().min;
            let (marker, font, color) = match start {
                Some(first) => (
                    format!("{}.", first + n as u64),
                    sans(13., Weight::SemiBold),
                    t.c.accent_dim,
                ),
                None if nested => ("·".into(), sans(16., Weight::Bold), t.c.text_faint),
                None => ("▸".into(), sans(12., Weight::Regular), t.c.accent_dim),
            };
            // Absolute, 16px or 22px left of the item's box.
            let (x, align) = match start {
                Some(_) => (18., egui::Align2::RIGHT_CENTER),
                None => (6., egui::Align2::LEFT_CENTER),
            };
            let mid = at.y + font.size * 1.55 / 2.;
            ui.painter()
                .text(pos2(at.x + x, mid), align, marker, font, color);
            let room = Rect::from_min_max(
                pos2(at.x + 26., at.y),
                pos2(ui.max_rect().right().max(at.x + 27.), at.y + 1e6),
            );
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(n).max_rect(room));
            child.spacing_mut().item_spacing.y = 0.;
            self.lists += 1;
            let look = self.look.clone();
            self.within(Inside::Item, look, |r| r.item(&mut child, item));
            self.lists -= 1;
            let bottom = child.min_rect().bottom().max(at.y + self.look.line_height);
            let right = child.min_rect().right();
            ui.allocate_rect(Rect::from_min_max(at, pos2(right, bottom)), Sense::hover());
        }
    }

    fn item(&mut self, ui: &mut Ui, item: &Item) {
        let Some(done) = item.task else {
            self.children(ui, &item.body, true);
            return;
        };
        let (first, rest) = match item.body.split_first() {
            Some((Block::Text(text) | Block::Paragraph(text), rest)) => (text.as_slice(), rest),
            _ => (&[][..], item.body.as_slice()),
        };
        let look = self.look.clone();
        self.text(ui, first, &look, Some(done));
        if !rest.is_empty() {
            self.children(ui, rest, false);
        }
    }

    fn quote(&mut self, ui: &mut Ui, blocks: &[Block]) {
        let t = self.t;
        let diff = self.style.surface == Surface::Diff;
        let (fill, line, width, pad) = if diff {
            let accent = t.c.accent_primary;
            (with_alpha(accent, 0.04), accent, 3.0, 4)
        } else {
            (t.c.hover_bg_subtle, t.c.text_faint, 2.0, 8)
        };
        let look = Look {
            color: t.c.text_muted,
            italic: true,
            ..self.look.clone()
        };
        let resp = Frame::NONE
            .fill(fill)
            .corner_radius(CornerRadius {
                nw: 0,
                sw: 0,
                ne: 6,
                se: 6,
            })
            .inner_margin(Margin {
                left: 14 + width as i8,
                right: 14,
                top: pad,
                bottom: pad,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let left = self.within(Inside::Quote, look, |r| r.children(ui, blocks, false));
                ui.add_space(left);
            })
            .response;
        ui.painter().vline(
            resp.rect.left() + width / 2.,
            resp.rect.y_range(),
            Stroke::new(width, line),
        );
    }

    fn callout(&mut self, ui: &mut Ui, blocks: &[Block]) {
        let t = self.t;
        let mut look = Look {
            color: t.c.text_primary,
            ..self.look.clone()
        };
        look.code.fill = with_alpha(t.c.accent_primary, 0.1);
        look.code.color = t.c.accent_primary;
        let resp = Frame::NONE
            .fill(t.c.chat_system_bg)
            .stroke(Stroke::new(1., t.c.accent_bg_strong))
            .corner_radius(CornerRadius {
                nw: 0,
                sw: 0,
                ne: 8,
                se: 8,
            })
            .inner_margin(Margin {
                left: 18,
                right: 16,
                top: 12,
                bottom: 12,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let left = self.within(Inside::Callout, look, |r| r.children(ui, blocks, false));
                ui.add_space(left);
            })
            .response;
        ui.painter().vline(
            resp.rect.left() + 1.5,
            resp.rect.y_range(),
            Stroke::new(3., t.c.accent_primary),
        );
    }

    fn details(
        &mut self,
        ui: &mut Ui,
        summary: &[Inline],
        open: bool,
        body: &[Block],
        id: (S, usize),
    ) {
        let id = ui.make_persistent_id(("details", id));
        let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(open);
        let look = self.loose();
        let fallback = parse_inline("Details");
        let summary = if summary.is_empty() {
            &fallback
        } else {
            summary
        };
        let at = ui.cursor().min;
        let mark = Rect::from_min_size(at, vec2(14., look.line_height));
        let c = mark.left_center() + vec2(5., 0.);
        let tip = if open {
            vec![c + vec2(-4.5, -4.), c + vec2(4.5, -4.), c + vec2(0., 4.5)]
        } else {
            vec![c + vec2(-4., -4.5), c + vec2(4.5, 0.), c + vec2(-4., 4.5)]
        };
        ui.painter()
            .add(egui::Shape::convex_polygon(tip, look.color, Stroke::NONE));
        let row = ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(14.);
            ui.vertical(|ui| self.text(ui, summary, &look, None));
        });
        let area = row.response.rect.union(mark);
        let resp = ui
            .interact(area, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_temp(id, open));
        }
        if open {
            let left = self.children(ui, body, false);
            ui.add_space(left);
        }
    }
}

#[cfg(test)]
mod tests;
