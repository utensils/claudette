//! Whitespace marks in the selection: selected spaces show as dots and
//! selected tabs as arrows.
use super::buffer::{Pos, Selection};
use egui::{Color32, Galley, Painter, Pos2, Stroke, pos2, vec2};

/// Which characters of `line` to mark: its columns from `skip` on, as `text`.
fn marks<'a>(
    sels: &'a [Selection],
    line: usize,
    text: &'a str,
    skip: usize,
) -> impl Iterator<Item = (usize, bool)> + 'a {
    let selected = move |col| {
        let at = Pos::new(line, col);
        sels.iter().any(|s| {
            let (a, b) = s.range();
            a <= at && at < b
        })
    };
    let blank = text.chars().enumerate();
    let blank = blank.filter(|(_, c)| matches!(c, ' ' | '\t'));
    blank
        .map(move |(i, c)| (skip + i, c == '\t'))
        .filter(move |(col, _)| selected(*col))
}

/// Draw them over `g`, the layout of `text` at `origin`.
pub fn paint(
    p: &Painter,
    sels: &[Selection],
    line: usize,
    (text, skip): (&str, usize),
    (g, origin): (&Galley, Pos2),
    color: Color32,
) {
    let touched = |s: &Selection| {
        let (a, b) = s.range();
        a != b && (a.line..=b.line).contains(&line)
    };
    if !sels.iter().any(touched) {
        return;
    }
    let (mut row, mut start) = (0, 0);
    for (col, tab) in marks(sels, line, text, skip) {
        let col = col - skip;
        while let Some(r) = g.rows.get(row)
            && col >= start + r.char_count_including_newline().0
        {
            start += r.char_count_including_newline().0;
            row += 1;
        }
        let Some(r) = g.rows.get(row) else { return };
        let x = |c: usize| origin.x + r.pos.x + r.x_offset(egui::text::CharIndex(c - start));
        let (left, right) = (x(col), x(col + 1));
        let h = r.row.size.y;
        let y = origin.y + r.pos.y + h / 2.;
        if !tab {
            p.circle_filled(pos2((left + right) / 2., y), h * 0.055, color);
            continue;
        }
        let tip = pos2((left + h * 0.45).min(right - 1.), y);
        let stroke = Stroke::new(1., color);
        let head = h * 0.13;
        p.line_segment([pos2(left + 1., y), tip], stroke);
        p.line_segment([tip - vec2(head, head), tip], stroke);
        p.line_segment([tip - vec2(head, -head), tip], stroke);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Doc, EditorPrefs, view};

    fn sel(a: (usize, usize), b: (usize, usize)) -> Selection {
        Selection {
            anchor: Pos::new(a.0, a.1),
            head: Pos::new(b.0, b.1),
        }
    }

    #[test]
    fn only_selected_blanks_are_marked() {
        let sels = [sel((0, 5), (0, 1)), sel((1, 2), (3, 1))];
        let on = |line, text, skip| marks(&sels, line, text, skip).collect::<Vec<_>>();
        assert_eq!(on(0, "a b\tc d", 0), [(1, false), (3, true)]);
        assert_eq!(on(0, "\tc d", 3), [(3, true)]);
        assert_eq!(on(1, " \t x\r", 0), [(2, false)]);
        assert_eq!(on(2, " x ", 0), [(0, false), (2, false)]);
        assert_eq!(on(3, "  ", 0), [(0, false)]);
        assert_eq!(on(4, "  ", 0), []);
    }

    /// Dots and lines painted for `text` with `s` selected.
    fn painted(text: &str, s: Selection) -> (usize, usize) {
        let mut d = Doc::new("w", "a.txt");
        d.load(text);
        d.select(s);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut found = (0, 0);
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(600., 400.))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let rect = ui.available_rect_before_wrap();
                view::code_area(ui, &t, &mut d, &EditorPrefs::default(), rect);
            });
            out.textures_delta.clear();
            let count = |f: fn(&egui::Shape) -> bool| {
                let shapes = out.shapes.iter();
                shapes.filter(|s| f(&s.shape)).count()
            };
            found = (
                count(|s| matches!(s, egui::Shape::Circle(_))),
                count(|s| matches!(s, egui::Shape::LineSegment { .. })),
            );
        }
        found
    }

    #[test]
    fn both_layouts_draw_dots_and_arrows() {
        let long = format!("a b\tc d\n{}", "x".repeat(1_200_000));
        for text in ["a b\tc d\n", &long] {
            let (none, lines) = painted(text, sel((0, 0), (0, 0)));
            let (dots, arrows) = painted(text, sel((0, 0), (0, 5)));
            assert_eq!((dots - none, arrows - lines), (1, 3));
        }
    }
}
