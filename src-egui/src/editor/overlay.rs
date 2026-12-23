//! Level-3 overlays inside the editor: the find widget (top right:
//! query, `Aa`, `3 of 18`, prev/next, close; plus a replace row) and the
//! Go to Line bar (top centre).

use egui::{
    Align, Area, Frame, Id, Key, Layout, Margin, Modifiers, Order, Rect, Stroke, TextEdit, Ui,
    pos2, vec2,
};

use super::Doc;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{icon_button_sized, radius, text};

const FIND_W: f32 = 500.0;
/// Below this the options get their own row.
const FIND_ONE_ROW: f32 = 400.0;

fn find_width(code: Rect) -> f32 {
    (code.width() - 24.).clamp(225., FIND_W)
}

/// Height the widget takes, for panes where it must not cover text.
pub fn find_height(f: &super::find::FindState, code: Rect) -> f32 {
    let rows = 1 + f.replace_open as u8 + (find_width(code) < FIND_ONE_ROW) as u8;
    f32::from(rows) * 32. + 8.
}

pub(super) fn widget_frame(t: &ThemeTokens) -> Frame {
    Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(t.radii.sm))
        .shadow(t.shadow_md.to_egui())
        .inner_margin(Margin::symmetric(6, 4))
}

pub(super) fn input(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut String,
    hint: &str,
    id: Id,
    width: f32,
) -> egui::Response {
    let focused = ui.memory(|m| m.has_focus(id));
    Frame::NONE
        .fill(t.c.app_bg)
        .stroke(Stroke::new(
            1.0,
            if focused {
                t.c.accent_primary
            } else {
                t.c.divider
            },
        ))
        .corner_radius(radius(2.0))
        .inner_margin(Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.add(
                TextEdit::singleline(value)
                    .id(id)
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .desired_width(width)
                    .font(sans(Type::Caption.size(), Weight::Regular))
                    .text_color(t.c.text_primary)
                    .hint_text(text(hint, Type::Caption, t.c.text_dim)),
            )
        })
        .inner
}

/// Find options: text glyphs, not icons. True when flipped.
fn option(ui: &mut Ui, t: &ThemeTokens, on: &mut bool, glyph: &str, label: &str) -> bool {
    let active = *on;
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 20.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let (bg, fg) = if active {
            (t.c.selected_bg, t.c.text_primary)
        } else if resp.hovered() {
            (t.c.hover_bg, t.c.text_muted)
        } else {
            (egui::Color32::TRANSPARENT, t.c.text_dim)
        };
        ui.painter().rect_filled(rect, radius(t.radii.sm), bg);
        if active {
            ui.painter().rect_stroke(
                rect,
                radius(t.radii.sm),
                Stroke::new(1.0, t.c.accent_primary),
                egui::StrokeKind::Inside,
            );
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            sans(Type::Caption.size(), Weight::Medium),
            fg,
        );
        if glyph == "ab" {
            let y = rect.bottom() - 4.;
            let x = rect.center().x - 7.0..=rect.center().x + 7.0;
            ui.painter().hline(x, y, Stroke::new(1., fg));
        }
    }
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, label)
    });
    if resp.clicked() {
        *on = !active;
    }
    resp.clicked()
}

/// Match Case, Whole Word, Regular Expression, Find in Selection.
fn options(ui: &mut Ui, t: &ThemeTokens, f: &mut super::find::FindState, scope: &mut bool) {
    let mac = cfg!(target_os = "macos");
    let tip = |name: &str, key: &str| {
        if mac {
            format!("{name} (⌥⌘{key})")
        } else {
            format!("{name} (Alt+{key})")
        }
    };
    option(ui, t, &mut f.case_sensitive, "Aa", &tip("Match Case", "C"));
    option(
        ui,
        t,
        &mut f.whole_word,
        "ab",
        &tip("Match Whole Word", "W"),
    );
    option(
        ui,
        t,
        &mut f.regex,
        ".*",
        &tip("Use Regular Expression", "R"),
    );
    option(ui, t, scope, "≡", &tip("Find in Selection", "L"));
}

/// A key pressed while `id` has focus, consumed before the TextEdit sees it.
pub(super) fn take_key(ui: &Ui, id: Id, m: Modifiers, k: Key) -> bool {
    ui.memory(|mem| mem.has_focus(id)) && ui.input_mut(|i| i.consume_key(m, k))
}

/// Returns true when the editor should take focus back (find closed).
pub fn find_widget(ui: &mut Ui, t: &ThemeTokens, doc: &mut Doc, code: Rect) -> bool {
    let base = Id::unique(("find", &doc.workspace_id, &doc.path));
    let qid = base.with("q");
    let rid = base.with("r");
    let (version, caret) = (doc.version, doc.sel.head);
    let Some(f) = doc.find.as_mut() else {
        return false;
    };
    f.refresh(&doc.buf, version, caret);
    // Keep asking until it sticks: a new Area's first frame is an invisible
    // sizing pass, and egui drops focus from widgets that aren't interactive.
    if f.focus {
        if ui.memory(|m| m.has_focus(qid)) {
            f.focus = false;
        } else {
            ui.memory_mut(|m| m.request_focus(qid));
        }
    }
    // Enter / Shift+Enter step, Esc closes (VS Code's find widget keys).
    let mut step: Option<bool> = None;
    let mut close = false;
    let mut replace_one = false;
    let mut replace_all = false;
    if take_key(ui, qid, Modifiers::SHIFT, Key::Enter) {
        step = Some(false);
    } else if take_key(ui, qid, Modifiers::NONE, Key::Enter) {
        step = Some(true);
    }
    if take_key(ui, rid, Modifiers::COMMAND, Key::Enter) {
        replace_all = true;
    } else if take_key(ui, rid, Modifiers::NONE, Key::Enter) {
        replace_one = true;
    }
    let selected = doc.sel.range();
    let mut scoped = f.scope.is_some();
    let was_scoped = scoped;
    // The option keys work from both inputs.
    let mods = if cfg!(target_os = "macos") {
        Modifiers::COMMAND | Modifiers::ALT
    } else {
        Modifiers::ALT
    };
    for id in [qid, rid] {
        f.case_sensitive ^= take_key(ui, id, mods, Key::C);
        f.whole_word ^= take_key(ui, id, mods, Key::W);
        f.regex ^= take_key(ui, id, mods, Key::R);
        scoped ^= take_key(ui, id, mods, Key::L);
    }
    let select_all = take_key(ui, qid, Modifiers::ALT, Key::Enter);
    // Tab / Shift+Tab hop between the find and replace inputs.
    if f.replace_open && take_key(ui, qid, Modifiers::NONE, Key::Tab) {
        ui.memory_mut(|m| m.request_focus(rid));
    } else if take_key(ui, rid, Modifiers::SHIFT, Key::Tab) {
        ui.memory_mut(|m| m.request_focus(qid));
    }
    if take_key(ui, qid, Modifiers::NONE, Key::Escape)
        || take_key(ui, rid, Modifiers::NONE, Key::Escape)
    {
        close = true;
    }
    let can_replace = !doc.buf.read_only();
    let width = find_width(code);
    let one_row = width >= FIND_ONE_ROW;
    let label_w = if width < 310. { 48. } else { 86. };
    let extra = if one_row { 82. } else { -26. };
    let field = (width - label_w - extra - if can_replace { 144. } else { 120. }).clamp(44., 196.);
    let pos = pos2((code.right() - width - 18.0).max(code.left()), code.top());
    let label = f.count_label();
    let has = !f.matches.is_empty();
    let before = f.searched();
    Area::new(base)
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            widget_frame(t).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                ui.horizontal(|ui| {
                    let chevron = if f.replace_open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    };
                    if can_replace
                        && icon_button_sized(ui, t, chevron, "Toggle Replace", false, 14.0, 3.0)
                            .clicked()
                    {
                        f.replace_open = !f.replace_open;
                    }
                    input(ui, t, &mut f.query, "Find", qid, field);
                    if one_row {
                        options(ui, t, f, &mut scoped);
                    }
                    let (r, _) = ui.allocate_exact_size(vec2(label_w, 20.0), egui::Sense::hover());
                    let color = if !f.query.is_empty() && !has {
                        t.c.accent_error
                    } else {
                        t.c.text_muted
                    };
                    let abbreviated = if !has || label.len() <= 7 {
                        label.clone()
                    } else {
                        format!("{}/{}", f.current.unwrap_or(0) + 1, f.matches.len())
                    };
                    let g = crate::ui::primitives::truncated(
                        ui,
                        &abbreviated,
                        mono(Type::Meta.size(), Weight::Regular),
                        color,
                        r.width(),
                    );
                    ui.painter()
                        .galley(pos2(r.left(), r.center().y - g.size().y / 2.), g, color);
                    ui.interact(r, base.with("count"), egui::Sense::hover())
                        .on_hover_text(&label);
                    if icon_button_sized(
                        ui,
                        t,
                        "chevron-up",
                        "Previous Match (⇧Enter)",
                        false,
                        14.0,
                        3.0,
                    )
                    .clicked()
                    {
                        step = Some(false);
                    }
                    if icon_button_sized(
                        ui,
                        t,
                        "chevron-down",
                        "Next Match (Enter)",
                        false,
                        14.0,
                        3.0,
                    )
                    .clicked()
                    {
                        step = Some(true);
                    }
                    if icon_button_sized(ui, t, "close", "Close (Escape)", false, 14.0, 3.0)
                        .clicked()
                    {
                        close = true;
                    }
                });
                if !one_row {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        options(ui, t, f, &mut scoped);
                    });
                }
                if f.replace_open {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        input(ui, t, &mut f.replace, "Replace", rid, field);
                        if icon_button_sized(ui, t, "repeat", "Replace (Enter)", false, 14.0, 3.0)
                            .clicked()
                        {
                            replace_one = true;
                        }
                        if icon_button_sized(
                            ui,
                            t,
                            "check",
                            "Replace All (⌘Enter)",
                            false,
                            14.0,
                            3.0,
                        )
                        .clicked()
                        {
                            replace_all = true;
                        }
                    });
                }
            });
        });
    if scoped != was_scoped {
        let (a, b) = selected;
        f.scope = (scoped && a != b).then_some((a, b));
    }
    // Typing in the query jumps to the first match at/after the caret.
    let typed = before.as_ref() != Some(&f.key(version));
    if typed {
        f.refresh(&doc.buf, version, caret);
        if let Some(m) = f.current_match() {
            doc.select_match(m);
        }
    }
    if select_all && let Some(f) = &doc.find {
        let all = f.matches.iter().map(|m| super::Selection {
            anchor: m.start,
            head: m.end,
        });
        let all = all.collect();
        doc.select_many(all);
        return true;
    }
    if let Some(fwd) = step {
        doc.find_step(fwd);
    }
    if replace_one {
        doc.replace_current();
    }
    if replace_all {
        doc.replace_all();
    }
    if close {
        doc.find = None;
        return true;
    }
    false
}

/// Ctrl+G: `Go to line[:column]` bar. Returns true when it closed.
pub fn goto_bar(ui: &mut Ui, t: &ThemeTokens, doc: &mut Doc, code: Rect) -> bool {
    let id = Id::unique(("goto", &doc.workspace_id, &doc.path));
    let lines = doc.buf.line_count();
    let Some(q) = doc.goto.as_mut() else {
        return false;
    };
    if !ui.memory(|m| m.has_focus(id)) && q.is_empty() {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let enter = take_key(ui, id, Modifiers::NONE, Key::Enter);
    let esc = take_key(ui, id, Modifiers::NONE, Key::Escape);
    let w = (code.width() - 32.0).clamp(96.0, 360.);
    Area::new(id.with("area"))
        .order(Order::Foreground)
        .fixed_pos(pos2(code.center().x - w / 2.0, code.top() + 4.0))
        .show(ui.ctx(), |ui| {
            widget_frame(t).show(ui, |ui| {
                ui.set_width(w);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    input(
                        ui,
                        t,
                        q,
                        &format!("Go to line (1–{lines}), optionally :column"),
                        id,
                        w - 14.0,
                    );
                });
            });
        });
    if esc {
        doc.goto = None;
        return true;
    }
    if enter {
        let parsed = parse_goto(q);
        doc.goto = None;
        if let Some((line, col)) = parsed {
            doc.go_to_line(line, col);
        }
        return true;
    }
    false
}

/// `"42"`, `"42:7"`, `":42"` → (line, column), 1-based.
pub fn parse_goto(s: &str) -> Option<(usize, Option<usize>)> {
    let s = s.trim().trim_start_matches(':');
    let mut parts = s.splitn(2, [':', ',']);
    let line = parts.next()?.trim().parse::<usize>().ok()?;
    let col = parts.next().and_then(|c| c.trim().parse::<usize>().ok());
    Some((line.max(1), col))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_goto_input() {
        assert_eq!(parse_goto("42"), Some((42, None)));
        assert_eq!(parse_goto(" :42:7 "), Some((42, Some(7))));
        assert_eq!(parse_goto("0"), Some((1, None)));
        assert_eq!(parse_goto("abc"), None);
    }

    #[test]
    fn find_options_toggle_by_click_and_key_and_scope_to_the_selection() {
        use crate::editor::buffer::{Pos, Selection};
        use crate::ui::testing::Stage;
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        for width in [900., 300.] {
            let mut d = Doc::new("w", "a.txt");
            d.load("cat concat\ncat\ncat");
            d.open_find(false);
            let mut stage = Stage::new(width, 400.);
            let mut draw = |stage: &mut Stage, key: Option<Key>, click: Option<&str>| {
                let mut f = |ui: &mut Ui| {
                    find_widget(ui, &t, &mut d, ui.max_rect());
                };
                for _ in 0..3 {
                    stage.frame(vec![], Modifiers::NONE, &mut f);
                }
                if let Some(text) = click {
                    let at = stage.at(text).center();
                    stage.wait();
                    stage.click(at, &mut f);
                }
                if let Some(key) = key {
                    let mods = if cfg!(target_os = "macos") {
                        Modifiers::COMMAND | Modifiers::MAC_CMD | Modifiers::ALT
                    } else {
                        Modifiers::ALT
                    };
                    stage.key(key, mods, &mut f);
                }
                stage.frame(vec![], Modifiers::NONE, &mut f);
                let find = d.find.as_ref().unwrap();
                (find.matches.len(), find.scope.is_some())
            };
            // Seeded with the word at the caret.
            assert_eq!(draw(&mut stage, None, None), (4, false));
            assert_eq!(draw(&mut stage, Some(Key::W), None), (3, false));
            assert_eq!(draw(&mut stage, None, Some("ab")), (4, false));
            assert_eq!(draw(&mut stage, None, Some(".*")), (4, false));
            d.select(Selection {
                anchor: Pos::new(0, 4),
                head: Pos::new(1, 3),
            });
            let mut f = |ui: &mut Ui| {
                find_widget(ui, &t, &mut d, ui.max_rect());
            };
            let scope = stage.at("≡").center();
            stage.wait();
            stage.click(scope, &mut f);
            stage.frame(vec![], Modifiers::NONE, &mut f);
            assert_eq!(d.find.as_ref().unwrap().matches.len(), 2);
        }
    }
}
