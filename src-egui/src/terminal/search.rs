//! The Cmd+F bar of one pane and the matching
//! behind it.

use egui::{
    Align, Area, CornerRadius, Frame, Id, Layout, Margin, Order, Rect, Stroke, TextEdit, Ui, pos2,
    vec2,
};

use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::primitives::{icon_button, text};

/// The Cmd+F search overlay of one pane.
#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub query: String,
    /// `(screen row, start col, end col exclusive)` of every match. An end
    /// past the grid width runs on into the next (soft-wrapped) rows.
    pub matches: Vec<(u32, u16, u16)>,
    pub active: usize,
    pub just_opened: bool,
    /// Output arrived since the matches were computed.
    pub stale: bool,
    /// The frame the bar was last drawn, to close it once its pane was left.
    pub last_frame: u64,
    /// The query the matches were computed for.
    computed_for: Option<String>,
    /// Text of the active match's row, to find it again after more output.
    anchor: String,
}

impl SearchState {
    pub fn new(query: String) -> Self {
        Self {
            query,
            ..Default::default()
        }
    }

    /// The pane or tab holding the bar was left (search closes
    /// on a tab, pane, panel or workspace change).
    pub fn abandoned(&self, frame: u64, active_pane: bool) -> bool {
        !self.just_opened && (!active_pane || self.last_frame + 1 < frame)
    }

    /// Recompute after a new query (jumping to the newest match) or new
    /// output (staying on the current one without scrolling). Returns whether
    /// the active match should be scrolled into view.
    fn update(&mut self, lines: &[String], wrapped: &[bool], cols: u16) -> bool {
        let same_query = self.computed_for.as_deref() == Some(self.query.as_str());
        let previous = self.matches.get(self.active).copied();
        self.matches = find_matches(lines, wrapped, cols, &self.query);
        self.active = self.matches.len().saturating_sub(1);
        if same_query && let Some((row, col, _)) = previous {
            let line = |r: u32| lines.get(r as usize).map(String::as_str);
            let nearest = |same_text: bool| {
                self.matches
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| !same_text || (m.1 == col && line(m.0) == Some(&self.anchor)))
                    .min_by_key(|(_, m)| (m.0.abs_diff(row), m.1.abs_diff(col)))
                    .map(|(i, _)| i)
            };
            self.active = nearest(true).or_else(|| nearest(false)).unwrap_or(0);
        }
        self.computed_for = Some(self.query.clone());
        self.stale = false;
        self.remember(lines);
        !same_query
    }

    fn remember(&mut self, lines: &[String]) {
        if let Some(m) = self.matches.get(self.active) {
            self.anchor = lines.get(m.0 as usize).cloned().unwrap_or_default();
        }
    }
}

pub(super) fn show(
    ui: &mut Ui,
    terminals: &mut super::Terminals,
    t: &ThemeTokens,
    pane_id: u64,
    pane_rect: Rect,
) {
    let Some(pane) = terminals.panes.get_mut(&pane_id) else {
        return;
    };
    let Some(mut st) = pane.search.take() else {
        return;
    };
    st.last_frame = ui.ctx().cumulative_frame_nr();
    // At full width match the CSS controls. In a split, first shrink
    // the field and then hide the counter so the bar stays over this pane.
    let width = (pane_rect.width() - 18.0).clamp(134.0, 364.0);
    let counter_width = if width >= 230.0 { 62.0 } else { 0.0 };
    let input_width = (width - 120.0 - counter_width).clamp(14.0, 184.0);
    let input_id = Id::unique(("terminal-search", pane_id));
    let mut close = false;
    let mut step: i32 = 0;
    Area::new(Id::unique(("terminal-search-bar", pane_id)))
        .order(Order::Foreground)
        .fixed_pos(pos2(
            (pane_rect.right() - 12.0 - width).max(pane_rect.left()),
            pane_rect.top() + 8.0,
        ))
        .show(ui.ctx(), |ui| {
            Frame::NONE
                .fill(t.c.sidebar_bg)
                .stroke(Stroke::new(1.0, t.c.divider))
                .corner_radius(CornerRadius::same(t.radii.sm.round() as u8))
                .inner_margin(Margin::symmetric(8, 6))
                .shadow(t.shadow_md.to_egui())
                .show(ui, |ui| {
                    ui.set_width(width - 18.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let focused = ui.memory(|m| m.has_focus(input_id));
                        let resp = Frame::NONE
                            .fill(t.c.chat_input_bg)
                            .stroke(Stroke::new(
                                1.0,
                                if focused {
                                    t.c.accent_primary
                                } else {
                                    t.c.divider
                                },
                            ))
                            .corner_radius(CornerRadius::same(t.radii.sm.round() as u8))
                            .inner_margin(Margin::symmetric(8, 4))
                            .show(ui, |ui| {
                                ui.add(
                                    TextEdit::singleline(&mut st.query)
                                        .id(input_id)
                                        .frame(Frame::NONE)
                                        .margin(Margin::ZERO)
                                        .desired_width(input_width)
                                        .font(sans(12.0, Weight::Regular))
                                        .text_color(t.c.text_primary)
                                        .hint_text(text(
                                            tr("chat", "terminal_search_placeholder"),
                                            Type::Caption,
                                            t.c.text_dim,
                                        )),
                                )
                            })
                            .inner;
                        if st.just_opened {
                            resp.request_focus();
                            select_all(ui.ctx(), input_id, &st.query);
                            st.just_opened = false;
                        }
                        let (enter, shift, esc) = ui.input(|i| {
                            (
                                i.key_pressed(egui::Key::Enter),
                                i.modifiers.shift,
                                i.key_pressed(egui::Key::Escape),
                            )
                        });
                        if resp.lost_focus() && enter {
                            step = if shift { -1 } else { 1 };
                            resp.request_focus();
                        }
                        if esc {
                            close = true;
                        }
                        let counter = if st.matches.is_empty() {
                            if st.query.is_empty() {
                                String::new()
                            } else {
                                tr("chat", "chat_search_no_matches").to_string()
                            }
                        } else {
                            format!("{} / {}", st.active + 1, st.matches.len())
                        };
                        if counter_width > 0.0 {
                            ui.add_sized(
                                vec2(56.0, 22.0),
                                egui::Label::new(text(counter, Type::Caption, t.c.text_muted)),
                            );
                        }
                        if icon_button(
                            ui,
                            t,
                            "chevron-up",
                            tr("chat", "chat_search_prev_title"),
                            false,
                        )
                        .clicked()
                        {
                            step = -1;
                        }
                        if icon_button(
                            ui,
                            t,
                            "chevron-down",
                            tr("chat", "chat_search_next_title"),
                            false,
                        )
                        .clicked()
                        {
                            step = 1;
                        }
                        if icon_button(ui, t, "close", tr("chat", "chat_search_close_title"), false)
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
        });

    // The query outlives the bar (the panel owns it).
    terminals.search_query.clone_from(&st.query);
    if close {
        terminals.focus_request = Some(pane_id);
        return;
    }
    if st.stale || st.computed_for.as_deref() != Some(st.query.as_str()) {
        let lines = pane.engine.screen_lines();
        let wrapped = pane.engine.wrapped_rows(lines.len());
        if st.update(&lines, &wrapped, pane.engine.size().cols) {
            reveal(pane, &st);
        }
    }
    if step != 0 && !st.matches.is_empty() {
        let n = st.matches.len() as i32;
        st.active = ((st.active as i32 + step).rem_euclid(n)) as usize;
        st.remember(&pane.engine.screen_lines());
        reveal(pane, &st);
    }
    pane.search = Some(st);
}

fn select_all(ctx: &egui::Context, id: Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(0),
        CCursor::new(text.chars().count()),
    )));
    state.store(ctx, id);
}

/// Scroll so the active match is visible (roughly centred).
fn reveal(pane: &mut super::TerminalPane, st: &SearchState) {
    let Some(&(row, _, _)) = st.matches.get(st.active) else {
        return;
    };
    let sc = pane.engine.scroll_state();
    let row = row as u64;
    if row < sc.offset || row >= sc.offset + sc.len {
        pane.engine.scroll_to_row(row.saturating_sub(sc.len / 2));
    }
}

/// Case-insensitive matches as `(row, start col, end col)`, found across
/// soft wraps: `wrapped[i]` says row `i` continues row `i - 1`.
pub fn find_matches(
    lines: &[String],
    wrapped: &[bool],
    cols: u16,
    query: &str,
) -> Vec<(u32, u16, u16)> {
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = query.to_lowercase().chars().collect();
    let continues = |row: usize| wrapped.get(row).copied().unwrap_or(false);
    let mut out = Vec::new();
    let mut hay: Vec<char> = Vec::new();
    // `(row, offset in hay)` of every row of the logical line.
    let mut starts: Vec<(usize, usize)> = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        starts.push((row, hay.len()));
        hay.extend(line.to_lowercase().chars());
        if row + 1 < lines.len() && continues(row + 1) {
            let end = starts.last().map_or(0, |s| s.1) + usize::from(cols);
            hay.resize(hay.len().max(end), ' ');
            continue;
        }
        let mut i = 0;
        while i + needle.len() <= hay.len() {
            if hay[i..i + needle.len()] == needle[..] {
                let (row, start) = starts[starts.partition_point(|s| s.1 <= i) - 1];
                let col = i - start;
                out.push((row as u32, col as u16, (col + needle.len()) as u16));
                i += needle.len();
            } else {
                i += 1;
            }
        }
        hay.clear();
        starts.clear();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn matches_are_case_insensitive_and_non_overlapping() {
        let l = lines(&["Error: error", "", "aaaa"]);
        let none = [false; 3];
        assert_eq!(
            find_matches(&l, &none, 80, "error"),
            vec![(0, 0, 5), (0, 7, 12)]
        );
        assert_eq!(
            find_matches(&l, &none, 80, "aa"),
            vec![(2, 0, 2), (2, 2, 4)]
        );
        assert!(find_matches(&l, &none, 80, "").is_empty());
    }

    #[test]
    fn matches_span_soft_wrapped_rows() {
        let l = lines(&["say hel", "lo now", "lo"]);
        let wrapped = [false, true, false];
        assert_eq!(find_matches(&l, &wrapped, 7, "hello"), vec![(0, 4, 9)]);
        assert_eq!(find_matches(&l, &wrapped, 7, "now"), vec![(1, 3, 6)]);
        // A wrapped row keeps the trailing blanks the dump trimmed.
        let l = lines(&["ab", "cd"]);
        assert_eq!(
            find_matches(&l, &[false, true], 4, "ab  cd"),
            vec![(0, 0, 6)]
        );
        assert!(find_matches(&l, &[false, false], 4, "bc").is_empty());
    }

    #[test]
    fn output_keeps_the_active_match() {
        let mut s = SearchState {
            query: "hit".into(),
            ..Default::default()
        };
        let l = lines(&["hit one", "hit two", "hit three"]);
        assert!(s.update(&l, &[false; 3], 80), "a new query scrolls");
        assert_eq!(s.active, 2);
        s.active = 1;
        s.remember(&l);
        // Scrollback trimmed one row and new matches arrived.
        let l = lines(&["hit two", "hit three", "hit four"]);
        assert!(!s.update(&l, &[false; 3], 80), "output never scrolls");
        assert_eq!(s.matches[s.active], (0, 0, 3));
    }

    #[test]
    fn leaving_the_pane_abandons_the_bar() {
        let mut s = SearchState {
            last_frame: 10,
            ..Default::default()
        };
        assert!(!s.abandoned(11, true));
        assert!(s.abandoned(11, false));
        assert!(s.abandoned(20, true));
        s.just_opened = true;
        assert!(!s.abandoned(20, false));
    }
}
