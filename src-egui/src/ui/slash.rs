//! The chat and pinned-prompt editors share the same line-local picker.
//! TextEdit keeps character indices. Rust string edits need byte offsets.
use std::ops::Range;

use claudette::slash_commands::SlashCommand;
use egui::{
    Area, Frame, Id, Key, Margin, Modifiers, Order, Rect, Sense, Stroke, TextEdit, Ui, Vec2, pos2,
    vec2,
};

use crate::chat_state::{filter_slash, slash_query};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{radius, truncated};

// 13 px at 1.55 line height plus 8 px on each side.
const ROW: f32 = 13. * 1.55 + 16.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Chat,
    Insert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pick {
    #[default]
    Idle,
    Completed,
    Send,
}

impl Mode {
    fn query(self, text: &str, caret: usize) -> Option<(&str, Range<usize>)> {
        match self {
            Mode::Insert => query_at(text, caret),
            Mode::Chat => {
                let body = text.strip_prefix('/')?;
                let name = body.split(char::is_whitespace).next()?;
                Some((name, 0..1 + name.len()))
            }
        }
    }

    fn accept(
        self,
        run: bool,
        text: &mut String,
        range: Range<usize>,
        name: &str,
    ) -> (Pick, usize) {
        if self == Mode::Chat && run {
            // With arguments, submit exactly what was typed, including aliases.
            if range.end == text.len() {
                text.replace_range(range, &format!("/{name}"));
            }
            (Pick::Send, text.chars().count())
        } else {
            (Pick::Completed, insert(text, range, name))
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Picker {
    token: Option<String>,
    selected: usize,
    dismissed: bool,
}

fn query_at(text: &str, caret: usize) -> Option<(&str, Range<usize>)> {
    let cursor = text
        .char_indices()
        .nth(caret)
        .map_or(text.len(), |(i, _)| i);
    let start = text[..cursor].rfind('\n').map_or(0, |p| p + 1);
    let token = slash_query(&text[start..cursor])?;
    let end = text[cursor..]
        .find(char::is_whitespace)
        .map_or(text.len(), |n| cursor + n);
    Some((token, start..end))
}

fn insert(text: &mut String, range: Range<usize>, name: &str) -> usize {
    let start = range.start;
    let replacement = format!("/{name} ");
    text.replace_range(range, &replacement);
    text[..start + replacement.len()].chars().count()
}

impl Picker {
    /// Run before TextEdit. Chat runs on Enter/click and completes on
    /// Tab. The pinned-prompt editor only inserts into its current line.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &ThemeTokens,
        anchor: Rect,
        id: Id,
        commands: &[SlashCommand],
        text: &mut String,
        mode: Mode,
    ) -> Pick {
        if commands.is_empty() || !text.contains('/') {
            *self = Self::default();
            return Pick::Idle;
        }
        let caret = TextEdit::load_state(ui.ctx(), id)
            .and_then(|s| s.cursor.char_range())
            .map_or(usize::MAX, |range| range.primary.index.0);
        let Some((token, range)) = mode.query(text, caret) else {
            *self = Self::default();
            return Pick::Idle;
        };
        let changed = self.token.as_deref() != Some(token);
        if changed {
            self.token = Some(token.to_owned());
            self.selected = 0;
            self.dismissed = false;
        }
        if self.dismissed {
            return Pick::Idle;
        }
        let matches = filter_slash(commands, token);
        if matches.is_empty() {
            return Pick::Idle;
        }
        self.selected = self.selected.min(matches.len() - 1);
        let previous = self.selected;
        let mut complete = false;
        let mut run = false;
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                self.selected = (self.selected + 1).min(matches.len() - 1);
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                self.selected = self.selected.saturating_sub(1);
            }
            complete = i.consume_key(Modifiers::NONE, Key::Tab);
            run = i.consume_key(Modifiers::NONE, Key::Enter);
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                self.dismissed = true;
            }
        });
        if self.dismissed {
            ui.memory_mut(|m| m.request_focus(id));
            return Pick::Idle;
        }
        let reveal = changed || self.selected != previous;
        let shown = List {
            count: matches.len(),
            row: ROW,
            max_height: 290.,
            reveal,
        };
        run |= shown.show(
            ui,
            t,
            anchor,
            id.with("slash-popup"),
            &mut self.selected,
            |ui, r, i| {
                row(ui, t, r, matches[i]);
            },
        );
        if complete || run {
            let (result, caret) = mode.accept(run, text, range, &matches[self.selected].name);
            if let Some(mut state) = TextEdit::load_state(ui.ctx(), id) {
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(caret),
                    )));
                state.store(ui.ctx(), id);
            }
            ui.memory_mut(|m| m.request_focus(id));
            *self = Self::default();
            if result == Pick::Completed && mode == Mode::Chat {
                self.token = Some(
                    text.trim_start_matches('/')
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                );
                self.dismissed = true;
            }
            ui.ctx().request_repaint();
            return result;
        }
        Pick::Idle
    }
}

/// The composer's option list, above its card or below when there is more room.
pub struct List {
    pub count: usize,
    pub row: f32,
    pub max_height: f32,
    /// Scroll the selected row into view.
    pub reveal: bool,
}

impl List {
    /// Returns whether a row was clicked; it is then the selected one.
    pub fn show(
        self,
        ui: &Ui,
        t: &ThemeTokens,
        anchor: Rect,
        id: Id,
        selected: &mut usize,
        mut paint: impl FnMut(&Ui, Rect, usize),
    ) -> bool {
        let row = self.row;
        let mut clicked = false;
        let screen = ui.ctx().content_rect();
        let above = anchor.top() - screen.top();
        let below = screen.bottom() - anchor.bottom();
        let room = (above.max(below) - 20.).max(row);
        let height = (self.count as f32 * row).min(self.max_height).min(room);
        let y = if above >= height + 14. || above >= below {
            anchor.top() - height - 14.
        } else {
            anchor.bottom() + 4.
        };
        let width = (anchor.width() - 2.).min(screen.width() - 16.).max(16.);
        let x = (anchor.left() + 1.).min(screen.right() - width - 8.);
        Area::new(id)
            .order(Order::Foreground)
            .fixed_pos(pos2(x, y))
            .show(ui.ctx(), |ui| {
                Frame::NONE
                    .fill(t.c.sidebar_bg)
                    .stroke(Stroke::new(1.0, t.c.sidebar_border))
                    .corner_radius(radius(8.))
                    .shadow(t.shadow_lg.to_egui())
                    .inner_margin(Margin::same(4))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        ui.set_width(width - 10.);
                        let mut scroll = egui::ScrollArea::vertical().max_height(height);
                        if self.reveal {
                            let offset = (*selected as f32 * row - height / 2.).max(0.);
                            scroll = scroll.vertical_scroll_offset(offset);
                        }
                        scroll.show_rows(ui, row, self.count, |ui, visible| {
                            for i in visible {
                                let size = vec2(ui.available_width(), row);
                                let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                                let moved = |i: &egui::InputState| i.pointer.delta() != Vec2::ZERO;
                                if resp.hovered() && resp.ctx.input(moved) {
                                    *selected = i;
                                }
                                if i == *selected {
                                    ui.painter().rect_filled(r, radius(6.), t.c.selected_bg);
                                }
                                paint(ui, r, i);
                                if resp.clicked() {
                                    *selected = i;
                                    clicked = true;
                                }
                            }
                        });
                    });
            });
        clicked
    }
}

fn row(ui: &Ui, t: &ThemeTokens, rect: Rect, command: &SlashCommand) {
    let rect = rect.shrink2(vec2(12., 0.));
    let width = rect.width().max(1.);
    let mut x = rect.left();
    let mut part = |text: &str, font, color, gap: f32, max: f32| {
        x += gap;
        let room = (rect.right() - x).min(max);
        if room < 6. {
            return;
        }
        let g = truncated(ui, text, font, color, room);
        let size = g.size();
        ui.painter()
            .galley(pos2(x, rect.center().y - size.y / 2.), g, color);
        x += size.x;
    };
    part("/", sans(13., Weight::Regular), t.c.text_dim, 0., width);
    part(
        &command.name,
        mono(13., Weight::Medium),
        t.c.accent_primary,
        2.,
        width * 0.72,
    );
    if let Some(hint) = &command.argument_hint {
        part(
            hint,
            mono(12., Weight::Regular),
            t.c.text_muted.gamma_multiply(0.7),
            8.,
            width * 0.46,
        );
    }
    part(
        &command.description,
        sans(12., Weight::Regular),
        t.c.text_dim,
        12.,
        width,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_accepts_on_enter_preserves_arguments_and_completes_on_tab() {
        for (source, run, pick, expected) in [
            ("/mo", true, Pick::Send, "/model"),
            ("/mo", false, Pick::Completed, "/model "),
            ("/MoDeL other/haiku", true, Pick::Send, "/MoDeL other/haiku"),
            ("/model haiku\nmore", true, Pick::Send, "/model haiku\nmore"),
        ] {
            let mut text = source.to_owned();
            let (_, range) = Mode::Chat.query(&text, 0).unwrap();
            let (result, caret) = Mode::Chat.accept(run, &mut text, range, "model");
            assert_eq!(result, pick);
            assert_eq!(text, expected);
            assert_eq!(caret, text.chars().count());
        }
        let mut text = "Notes\n/mo".to_string();
        assert!(Mode::Chat.query(&text, 9).is_none());
        let (_, range) = Mode::Insert.query(&text, 9).unwrap();
        assert_eq!(
            Mode::Insert.accept(true, &mut text, range, "model").0,
            Pick::Completed
        );
        assert_eq!(text, "Notes\n/model ");
    }

    #[test]
    fn completes_only_the_current_token_at_a_unicode_caret() {
        let mut text = "🐢é\n/review other\n/tail".to_string();
        let (token, range) = query_at(&text, 6).unwrap();
        assert_eq!(token, "re");
        assert_eq!(&text[range.clone()], "/review");
        let caret = insert(&mut text, range, "retry");
        assert_eq!(text, "🐢é\n/retry  other\n/tail");
        assert_eq!(caret, 10);
        assert_eq!(query_at("inline /rev", 11), None);
        assert_eq!(query_at("/review foo", 10), None);
        assert_eq!(query_at("/", 1), Some(("", 0..1)));
    }
}
