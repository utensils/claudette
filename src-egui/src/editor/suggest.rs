//! The list of suggestions while typing: from the language server when one
//! runs (`intel::complete`), else the words of the file. A server's quick
//! fixes use the same list.
use super::Doc;
use super::buffer::{Pos, byte_of, is_word};
use super::intel::{self, complete};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};
use crate::ui::markdown::{self, Block, Surface};
use crate::ui::primitives::{radius, truncated};
use claudette::lsp::{Item, Items, TextEdit};
use egui::{Area, Frame, Id, Key, Modifiers, Order, Rect, ScrollArea, Sense, Stroke, Ui, vec2};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Words,
    Server {
        /// The answer the items are from.
        id: u64,
        asked_at: Pos,
        /// Typing on needs a new answer.
        more: bool,
    },
    Actions(u64),
}

/// What the server says about the picked item.
#[derive(Debug)]
struct Detail {
    index: usize,
    /// Until the answer is here.
    waiting: Option<u64>,
    blocks: Vec<Block>,
    extra: Option<Vec<TextEdit>>,
}

#[derive(Debug)]
pub struct Suggest {
    items: Arc<Items>,
    /// The items that fit what is typed, best first.
    shown: Vec<u32>,
    pick: usize,
    pub start: Pos,
    pub source: Source,
    /// The user went through the list.
    chosen: bool,
    reveal: bool,
    detail: Option<Detail>,
}

/// Lower is better; `None` when `typed` is not in `word`, in order.
fn rank(word: &str, typed: &str) -> Option<u8> {
    if word.starts_with(typed) {
        return Some(0);
    }
    // Most words end here, before anything is copied.
    let first = |s: &str| s.chars().next().map(|c| c.to_lowercase().next());
    if first(word) != first(typed) {
        return None;
    }
    let lower = word.to_lowercase();
    let typed = typed.to_lowercase();
    if lower.starts_with(&typed) {
        return Some(1);
    }
    let mut rest = lower.chars();
    typed.chars().all(|c| rest.any(|r| r == c)).then_some(2)
}

/// The words of the file that fit what is typed. The next character is
/// looked up among them instead of in the whole file.
#[derive(Debug)]
pub struct Words {
    start: Pos,
    version: u64,
    typed: String,
    found: Vec<String>,
}

impl Suggest {
    pub fn new(items: Arc<Items>, start: Pos, source: Source) -> Self {
        Self {
            shown: Vec::new(),
            pick: 0,
            items,
            start,
            source,
            chosen: false,
            reveal: true,
            detail: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.shown
            .iter()
            .map(|&i| self.items[i as usize].label.as_str())
    }

    fn picked(&self) -> Option<(usize, &Item)> {
        let i = *self.shown.get(self.pick)? as usize;
        Some((i, &self.items[i]))
    }

    /// Keep what fits the text before the caret.
    pub fn filter(&mut self, d: &Doc) {
        let caret = d.sel.head;
        let items = &self.items;
        self.shown = if matches!(self.source, Source::Server { .. }) {
            self.items
                .fit(caret.into(), self.start.col, d.before(caret))
        } else {
            (0..items.len() as u32).collect()
        };
        let preselected = |i: &u32| items[*i as usize].preselect;
        let first = (caret == self.start).then(|| self.shown.iter().position(preselected));
        self.pick = first.flatten().unwrap_or(0);
        self.chosen = false;
        self.reveal = true;
    }

    /// What accepting `item` replaces. The server's range ends where the
    /// caret was when it was asked.
    fn place(&self, item: &Item, caret: Pos) -> (Pos, Pos) {
        let (Some((a, b)), Source::Server { asked_at, .. }) = (item.span, self.source) else {
            return (self.start, caret);
        };
        let past = if b.line == asked_at.line {
            b.col.saturating_sub(asked_at.col)
        } else {
            0
        };
        (
            Pos::from(a).min(caret),
            Pos::new(caret.line, caret.col + past),
        )
    }

    pub fn on_detail(&mut self, id: u64, index: usize, doc: &str, extra: Vec<TextEdit>) {
        if let Some(d) = self.detail.as_mut().filter(|d| d.waiting == Some(id))
            && d.index == index
        {
            d.waiting = None;
            d.blocks = markdown::parse_blocks(doc);
            d.extra = Some(extra);
        }
    }
}

impl Doc {
    pub(super) fn typed_word(&self) -> (Pos, String) {
        let p = self.sel.head;
        let head = self.before(p);
        let word = head.trim_end_matches(is_word).len();
        let word = &head[word..];
        let n = word.chars().count();
        (Pos::new(p.line, p.col.saturating_sub(n)), word.to_owned())
    }

    /// Open or narrow the list. `asked`: ⌃Space, even with nothing typed.
    pub fn suggest(&mut self, asked: bool) {
        let old = self.suggest.take();
        let old = old.filter(|s| !matches!(s.source, Source::Actions(_)));
        let single = self.more.is_empty() && self.sel.is_empty();
        if !single || self.buf.paged() || self.buf.read_only() {
            return;
        }
        if self.completes() {
            self.suggest_by_server(old, asked);
        } else {
            self.suggest_words(asked, old.is_some());
        }
    }

    /// Every other word of the file that fits `typed`.
    fn words_like(&self, typed: &str) -> Vec<String> {
        let here = self.word_here(self.sel.head);
        let mut seen = HashSet::new();
        for (l, line) in self.buf.lines().iter().enumerate() {
            let mut at = 0;
            for word in line.split_inclusive(|c| !is_word(c)) {
                let from = at;
                at += word.len();
                let word = word.trim_end_matches(|c| !is_word(c));
                if word.len() > 1
                    && !word.starts_with(|c: char| c.is_ascii_digit())
                    && rank(word, typed).is_some()
                    && here.is_none_or(|h| h.0.line != l || byte_of(line, h.0.col) != from)
                {
                    seen.insert(word);
                }
            }
        }
        seen.into_iter().map(str::to_owned).collect()
    }

    pub(super) fn suggest_words(&mut self, asked: bool, was_open: bool) {
        let (start, typed) = self.typed_word();
        let number = typed.starts_with(|c: char| c.is_ascii_digit());
        if !asked && (typed.is_empty() || number || !was_open && !self.in_code(start)) {
            return;
        }
        let known = self.words.take().filter(|w| {
            w.start == start && typed.starts_with(&w.typed) && self.version - w.version <= 1
        });
        let words = known.map_or_else(|| self.words_like(&typed), |w| w.found);
        let fit = |w: String| Some((rank(&w, &typed)?, w));
        let mut found: Vec<(u8, String)> = words.into_iter().filter_map(fit).collect();
        found.sort_unstable();
        let shown = found.iter().filter(|w| w.1 != typed).take(100);
        let item = |(_, w): &(u8, String)| Item {
            label: w.clone(),
            ..Item::default()
        };
        let items: Vec<Item> = shown.map(item).collect();
        self.words = Some(Words {
            start,
            version: self.version,
            typed,
            found: found.into_iter().map(|w| w.1).collect(),
        });
        if items.is_empty() {
            return;
        }
        let items = Arc::new(Items::new(items));
        let mut list = Suggest::new(items, start, Source::Words);
        list.filter(self);
        self.suggest = Some(list);
    }

    fn accept_suggestion(&mut self) {
        let Some(s) = self.suggest.take() else { return };
        let Some((index, item)) = s.picked() else {
            return;
        };
        match s.source {
            Source::Words => {
                let word = item.label.clone();
                self.history.seal();
                self.replace_each(false, |_, c, _| {
                    (s.start, c.head, word.clone(), String::new())
                });
            }
            Source::Server { id, .. } => {
                let detail = s.detail.as_ref().filter(|d| d.index == index);
                let known = detail.and_then(|d| d.extra.as_deref());
                let place = s.place(item, self.sel.head);
                self.accept_item(item, place, known);
                if known.is_none() && item.extra.is_empty() {
                    intel::accept_later(self, id, index, place.0.line);
                }
            }
            Source::Actions(id) => self.act(id, index),
        }
    }

    /// Enter on the word that is already typed is a line break.
    fn nothing_to_accept(&self) -> bool {
        let Some(s) = &self.suggest else { return false };
        let Some((_, item)) = s.picked() else {
            return true;
        };
        let (from, to) = s.place(item, self.sel.head);
        matches!(s.source, Source::Server { .. })
            && !s.chosen
            && item.extra.is_empty()
            && !item.snippet
            && self.buf.text_range(from, to) == item.insert
            && !s.detail.as_ref().is_some_and(|d| {
                let extra = d.extra.as_ref();
                extra.is_some_and(|e| !e.is_empty())
            })
    }

    /// Keys the open list takes for itself.
    pub fn suggest_key(&mut self, key: Key, m: Modifiers) -> bool {
        if m != Modifiers::NONE || self.suggest.is_none() {
            return false;
        }
        if key == Key::Enter && self.nothing_to_accept() {
            self.suggest = None;
            return false;
        }
        let Some(s) = self.suggest.as_mut() else {
            return false;
        };
        let n = s.shown.len().max(1);
        match key {
            Key::ArrowDown => s.pick = (s.pick + 1) % n,
            Key::ArrowUp => s.pick = (s.pick + n - 1) % n,
            Key::PageDown => s.pick = (s.pick + 10).min(n - 1),
            Key::PageUp => s.pick = s.pick.saturating_sub(10),
            Key::Enter | Key::Tab => {
                self.accept_suggestion();
                return true;
            }
            Key::Escape => {
                self.suggest = None;
                return true;
            }
            _ => return false,
        }
        s.chosen = true;
        s.reveal = true;
        true
    }
}

/// The glyph for a `CompletionItemKind`.
fn icon(kind: u8) -> &'static str {
    match kind {
        1 => "lines",
        2..=4 => "code",
        7 | 8 | 13 | 22 | 25 => "layers",
        9 => "repository",
        14 => "key",
        15 => "file-code",
        17 | 18 => "file",
        19 => "folder",
        23 => "fast",
        complete::FIX => "auto-fix",
        complete::REFACTOR => "tools",
        _ => "variable",
    }
}

/// The list, under the line with the caret (or over it, near the bottom).
pub fn show(ui: &Ui, t: &ThemeTokens, doc: &mut Doc, caret: Rect, size: f32) {
    // Ask about the picked item once the list is on screen.
    if let Some(s) = doc.suggest.as_mut()
        && let Source::Server { id, .. } = s.source
        && let Some((index, item)) = s.picked()
        && s.detail.as_ref().is_none_or(|d| d.index != index)
    {
        s.detail = Some(Detail {
            index,
            waiting: doc.intel.ask_item(id, index),
            blocks: markdown::parse_blocks(&item.doc),
            extra: None,
        });
    }
    let Some(s) = doc.suggest.as_mut() else {
        return;
    };
    let row = caret.height();
    let font = mono(size, Weight::Regular);
    let small = mono(size * 0.92, Weight::Regular);
    let screen = ui.ctx().content_rect();
    let plain = s.source == Source::Words;
    let width = if plain { 280f32 } else { 440. }.min(screen.width() - 16.);
    let height = row * s.shown.len().min(12) as f32;
    let below = caret.bottom() + height + 8. <= screen.bottom();
    let y = if below {
        caret.bottom() + 1.
    } else {
        (caret.top() - height - 5.).max(screen.top())
    };
    let x = caret.left().min(screen.right() - width - 8.);
    let mut clicked = false;
    let frame = Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1., t.c.divider))
        .corner_radius(radius(t.radii.sm))
        .shadow(t.shadow_md.to_egui());
    Area::new(Id::unique("editor-suggest"))
        .order(Order::Foreground)
        .fixed_pos(egui::pos2(x, y))
        .show(ui.ctx(), |ui| {
            frame.inner_margin(1).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                let mut scroll = ScrollArea::vertical()
                    .min_scrolled_height(height)
                    .max_height(height);
                if std::mem::take(&mut s.reveal) {
                    let y = s.pick as f32 * row - height + row;
                    scroll = scroll.vertical_scroll_offset(y.max(0.));
                }
                scroll.show_rows(ui, row, s.shown.len(), |ui, rows| {
                    for i in rows {
                        let size = vec2(ui.available_width(), row);
                        let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                        let fill = if i == s.pick {
                            t.c.selected_bg
                        } else if resp.hovered() {
                            t.c.hover_bg
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        let p = ui.painter();
                        p.rect_filled(r, 0., fill);
                        let item = &s.items[s.shown[i] as usize];
                        let mut left = 8.;
                        if !plain {
                            let at = r.left_center() + vec2(15., 0.);
                            let at = Rect::from_center_size(at, vec2(14., 14.));
                            crate::ui::icons::paint(p, at, icon(item.kind), t.c.text_muted);
                            left = 28.;
                        }
                        let color = if item.deprecated {
                            t.c.text_dim
                        } else {
                            t.c.text_primary
                        };
                        let text = |s: &str, font: &egui::FontId, color, left: f32| {
                            let room = (width - 16. - left).max(0.);
                            let g = truncated(ui, s, font.clone(), color, room);
                            let at = r.left_center() + vec2(left, -g.size().y / 2.);
                            let place = Rect::from_min_size(at, g.size());
                            ui.painter().galley(at, g, color);
                            place
                        };
                        let name = text(&item.label, &font, color, left);
                        left += name.width();
                        if item.deprecated {
                            let line = Stroke::new(1., t.c.text_dim);
                            ui.painter().hline(name.x_range(), name.center().y, line);
                        }
                        let dim = t.c.text_dim;
                        if !item.suffix.is_empty() {
                            left += text(&item.suffix, &small, dim, left).width();
                        }
                        let room = width - left - 28.;
                        if !item.detail.is_empty() && room > 40. {
                            let g = truncated(ui, &item.detail, small.clone(), dim, room);
                            let at = r.right_center() - vec2(g.size().x + 10., g.size().y / 2.);
                            ui.painter().galley(at, g, dim);
                        }
                        if resp.clicked() {
                            s.pick = i;
                            clicked = true;
                        }
                    }
                });
            });
        });
    if let Some(d) = s.detail.as_ref().filter(|d| !d.blocks.is_empty()) {
        // On the side with more room.
        let right = screen.right() - (x + width) - 12.;
        let left = x - screen.left() - 12.;
        let room = right.max(left);
        if room >= 180. {
            let w = room.min(420.);
            let at = if right >= left {
                egui::pos2(x + width + 3., y)
            } else {
                egui::pos2(x - w - 5., y)
            };
            Area::new(Id::unique("editor-suggest-detail"))
                .order(Order::Foreground)
                .constrain(true)
                .fixed_pos(at)
                .show(ui.ctx(), |ui| {
                    frame
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(w - 22.);
                            let style = markdown::Style::preview(t, Surface::Plan);
                            ScrollArea::vertical()
                                .id_salt(d.index)
                                .min_scrolled_height((row * 12.).max(200.))
                                .max_height((row * 12.).max(200.))
                                .show(ui, |ui| {
                                    markdown::render_blocks(ui, t, &d.blocks, &style, "suggest");
                                });
                        });
                });
        }
    }
    if clicked {
        doc.accept_suggestion();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(path: &str, text: &str, keys: &str) -> Doc {
        let mut d = Doc::new("w", path);
        d.load(text);
        let end = d.buf.end();
        d.move_to(end, false);
        for c in keys.chars() {
            d.type_text(&c.to_string());
            d.suggest(false);
        }
        d
    }

    fn items(d: &Doc) -> Vec<&str> {
        let list = d.suggest.as_ref();
        list.map_or(Vec::new(), |s| s.labels().collect())
    }

    #[test]
    fn every_kind_of_item_has_a_glyph() {
        for kind in 0..=u8::MAX {
            assert!(crate::ui::icons::has(icon(kind)), "{kind}");
        }
    }

    #[test]
    fn words_of_the_file_are_offered_best_first_and_replace_the_typed_part() {
        let text = "let value = Vacant; valid(vx_lue) ";
        let mut d = typed("a.rs", text, "val");
        assert_eq!(items(&d), ["valid", "value", "vx_lue"][..2]);
        assert!(d.suggest_key(Key::ArrowDown, Modifiers::NONE));
        assert!(d.suggest_key(Key::Enter, Modifiers::NONE));
        assert!(d.text().ends_with(") value"));
        assert!(d.suggest.is_none());
        d.undo();
        assert!(d.text().ends_with(") val"));
        assert_eq!(
            items(&typed("a.rs", text, "va")),
            ["valid", "value", "Vacant"]
        );
    }

    /// Typing on looks among the words found before; anything else does not.
    #[test]
    fn a_word_that_came_since_is_found() {
        let mut d = typed("a.rs", "value\n", "va");
        assert_eq!(items(&d), ["value"]);
        d.type_text("l");
        d.suggest(false);
        assert_eq!(items(&d), ["value"]);
        d.move_to(Pos::new(0, 0), false);
        d.insert("vault valid ", false);
        d.move_to(d.buf.end(), false);
        d.type_text("i");
        d.suggest(false);
        assert_eq!(items(&d), ["valid"]);
        d.delete(false, false, false);
        d.suggest(false);
        assert_eq!(items(&d), ["valid", "value", "vault"]);
    }

    #[test]
    fn comments_numbers_and_spaces_do_not_open_the_list() {
        assert!(items(&typed("a.rs", "value\n", "// v")).is_empty());
        assert!(items(&typed("a.rs", "x1 1x\n", "1")).is_empty());
        let mut d = typed("a.rs", "value\n", "v ");
        assert!(items(&d).is_empty());
        d.suggest(true);
        assert_eq!(items(&d), ["value"]);
        assert!(d.suggest_key(Key::Escape, Modifiers::NONE));
        assert!(!d.suggest_key(Key::Escape, Modifiers::NONE));
    }
}
