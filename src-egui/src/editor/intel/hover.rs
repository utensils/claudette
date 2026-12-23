//! What the code under the pointer is, and what is wrong with it.

use claudette::lsp::{self, Ask};
use egui::{Id, Pos2, Rect, Response, Ui, pos2, vec2};

use super::super::Doc;
use super::super::buffer::Pos;
use super::super::problems::{Problem, tint};
use super::{Do, card};
use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::markdown::{self, Block};

/// The pointer rests this long first, in seconds.
const REST: f64 = 0.35;
/// It may leave this long, to get to the card.
const AWAY: f64 = 0.25;

struct Target {
    from: Pos,
    to: Pos,
    /// Where the pointer was, and the row it was on.
    at: Rect,
    since: f64,
    version: u64,
}

/// Opened by Next Problem, at the caret.
struct Pinned {
    problem: Problem,
    caret: Pos,
    version: u64,
}

#[derive(Default)]
pub struct Hover {
    target: Option<Target>,
    asked: bool,
    id: Option<u64>,
    problems: Vec<Problem>,
    blocks: Vec<Block>,
    /// Where the card was drawn last.
    card: Option<Rect>,
    away: Option<f64>,
    pinned: Option<Pinned>,
}

impl Hover {
    pub(super) fn on_answer(&mut self, id: u64, hover: Option<lsp::Hover>) {
        if self.id.take_if(|i| *i == id).is_none() {
            return;
        }
        let Some(hover) = hover else { return };
        self.blocks = markdown::parse_blocks(&hover.text);
        if let (Some(target), Some((a, b))) = (&mut self.target, hover.span) {
            let (a, b) = (a.into(), b.into());
            if a <= target.from && target.to <= b {
                (target.from, target.to) = (a, b);
            }
        }
    }

    pub(super) fn pin(&mut self, problem: Problem) {
        let caret = problem.from;
        *self = Self {
            pinned: Some(Pinned {
                problem,
                caret,
                version: 0,
            }),
            ..Self::default()
        };
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned.is_some()
    }

    fn is_open(&self) -> bool {
        self.asked && !(self.problems.is_empty() && self.blocks.is_empty())
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }
}

/// The text layout, as far as the pointer needs it.
pub struct Grid {
    pub origin: Pos2,
    pub line_height: f32,
    pub char_width: f32,
    /// Where the text starts.
    pub left: f32,
}

/// Follow the pointer. `at`: the caret position nearest to a point.
pub fn track(
    ui: &Ui,
    t: &ThemeTokens,
    doc: &mut Doc,
    resp: &Response,
    grid: &Grid,
    mut at: impl FnMut(&mut Doc, Pos2) -> Pos,
) {
    let (now, down, raw) = ui.input(|i| (i.time, i.pointer.any_down(), i.pointer.hover_pos()));
    let in_card = |h: &Hover| {
        h.card
            .zip(raw)
            .is_some_and(|(r, p)| r.expand(4.).contains(p))
    };
    let stale = |h: &Hover| h.target.as_ref().is_some_and(|x| x.version != doc.version);
    if doc.intel.hover.is_pinned() {
        return;
    }
    if stale(&doc.intel.hover)
        || down && !in_card(&doc.intel.hover)
        || doc.suggest.is_some()
        || doc.intel.rename.is_some()
    {
        doc.intel.hover.close();
        return;
    }
    // The character under the pointer; past the end of a line there is none.
    let half = vec2(grid.char_width / 2., 0.);
    let pointer = resp.hover_pos().filter(|p| p.x >= grid.left);
    let under = pointer.map(|p| (p, at(doc, p - half)));
    let under = under.filter(|(_, q)| q.col < doc.buf.line_chars(q.line));
    let command = ui.input(|i| i.modifiers.command);
    if command
        && let Some((_, q)) = under
        && Do::Definition.offered(doc)
        && doc.word_here(q).is_some()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let hover = &mut doc.intel.hover;
    let same = under.is_some_and(|(_, q)| {
        let target = hover.target.as_ref();
        target.is_some_and(|x| x.from <= q && q < x.to)
    });
    let wait = |left: f64| {
        let left = std::time::Duration::from_secs_f64(left.max(0.01));
        ui.ctx().request_repaint_after(left);
    };
    if hover.is_open() {
        if same || in_card(hover) {
            hover.away = None;
        } else {
            let gone = now - *hover.away.get_or_insert(now);
            if gone >= AWAY {
                hover.close();
            } else {
                wait(AWAY - gone);
            }
        }
    } else if !same {
        hover.close();
        if let Some((p, q)) = under {
            let row = ((p.y - grid.origin.y) / grid.line_height).floor();
            let top = grid.origin.y + row * grid.line_height;
            let (from, to) = doc.word_here(q).filter(|w| q < w.1).unwrap_or((
                q,
                Pos {
                    line: q.line,
                    col: q.col + 1,
                },
            ));
            let x = p.x - (q.col - from.col) as f32 * grid.char_width;
            let x = x.max(grid.left);
            doc.intel.hover.target = Some(Target {
                from,
                to,
                at: Rect::from_min_max(pos2(x, top), pos2(p.x, top + grid.line_height)),
                since: now,
                version: doc.version,
            });
            wait(REST);
        }
    } else if !hover.asked {
        let rested = now - hover.target.as_ref().map_or(now, |x| x.since);
        if rested < REST {
            wait(REST - rested);
        } else if let Some((_, q)) = under {
            let problems = doc.problems.at(q).cloned().collect();
            let hover = &mut doc.intel.hover;
            (hover.asked, hover.problems) = (true, problems);
            if doc.intel.on && doc.intel.features.hover {
                let id = doc.intel.ask(Ask::Hover(q.into()));
                doc.intel.hover.id = Some(id);
            }
        }
    }
    let hover = &doc.intel.hover;
    let Some(target) = hover.target.as_ref().filter(|_| hover.is_open()) else {
        return;
    };
    let (from, fixes) = (target.from, Do::Actions.offered(doc));
    let mut fix = false;
    let drawn = card::show(ui, t, Id::unique("editor-hover"), target.at, |ui| {
        for (i, p) in hover.problems.iter().enumerate() {
            fix |= problem(ui, t, p, fixes && i == 0);
        }
        if !hover.problems.is_empty() && !hover.blocks.is_empty() {
            card::separator(ui, t);
        }
        card::text(ui, t, &hover.blocks, "hover");
    });
    doc.intel.hover.card = Some(drawn);
    if fix {
        quick_fix(doc, from);
    }
}

fn quick_fix(doc: &mut Doc, at: Pos) {
    doc.intel.hover.close();
    doc.move_to(at, false);
    doc.refocus = true;
    doc.intel(Do::Actions);
}

/// The card of Next Problem, while the caret stays there.
pub fn pinned(ui: &Ui, t: &ThemeTokens, doc: &mut Doc, caret: Rect) {
    let (version, head) = (doc.version, doc.sel.head);
    let Some(pin) = &mut doc.intel.hover.pinned else {
        return;
    };
    if pin.version == 0 {
        pin.version = version;
    }
    if pin.version != version || pin.caret != head {
        doc.intel.hover.close();
        return;
    }
    let (p, fixes) = (pin.problem.clone(), Do::Actions.offered(doc));
    let mut fix = false;
    card::show(ui, t, Id::unique("editor-problem"), caret, |ui| {
        fix = problem(ui, t, &p, fixes);
    });
    if fix {
        quick_fix(doc, head);
    }
}

/// One problem. True when its quick fix was clicked.
fn problem(ui: &mut Ui, t: &ThemeTokens, p: &Problem, fixes: bool) -> bool {
    let font = sans(12.5, Weight::Regular);
    let mut clicked = false;
    ui.horizontal_top(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(8., 17.), egui::Sense::hover());
        ui.painter()
            .circle_filled(dot.center(), 3.5, tint(t, p.severity));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            let text = egui::RichText::new(p.message.as_ref())
                .font(font.clone())
                .color(t.c.text_primary);
            ui.add(egui::Label::new(text).wrap());
            ui.horizontal(|ui| {
                if !p.source.is_empty() {
                    let text = egui::RichText::new(&p.source)
                        .font(sans(11.5, Weight::Regular))
                        .color(t.c.text_dim);
                    ui.add(egui::Label::new(text));
                }
                if fixes {
                    let text = egui::RichText::new(tr("chat", "editor_menu_edit_quick_fix"))
                        .font(sans(11.5, Weight::Regular))
                        .color(t.c.accent_primary);
                    let label = egui::Label::new(text).sense(egui::Sense::click());
                    let label = ui
                        .add(label)
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    clicked = label.clicked();
                }
            });
        });
    });
    clicked
}
