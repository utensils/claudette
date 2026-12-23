use super::*;

const TEXT: &str = "abc שלום עולם def";

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    install(&ctx);
    let mut out = ctx.run_ui(Default::default(), |_| {});
    out.textures_delta.clear();
    ctx
}

fn galley(ctx: &egui::Context, text: &str) -> Arc<Galley> {
    let font = egui::FontId::proportional(13.);
    ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, Color32::WHITE))
}

/// The characters of the first line from left to right.
fn shown(text: &str) -> String {
    let line = lines(&galley(&context(), text)).remove(0).expect("a line");
    let mut places: Vec<_> = line.places.iter().zip(text.chars()).collect();
    places.sort_by(|a, b| a.0.shown.min.total_cmp(&b.0.shown.min));
    places.into_iter().map(|(_, c)| c).collect()
}

fn reversed(text: &str) -> String {
    text.chars().rev().collect()
}

#[test]
fn words_run_from_right_to_left() {
    assert_eq!(shown(TEXT), format!("abc {} def", reversed("שלום עולם")));
    assert_eq!(
        shown("مرحبا بالعالم!"),
        format!("{}!", reversed("مرحبا بالعالم"))
    );
    // A number inside keeps its own order.
    let want = format!("{} 123 {}", reversed("שקלים"), reversed("עולה"));
    assert_eq!(shown("עולה 123 שקלים"), want);
}

/// `vendor/epaint`: egui's cursors, selection and copying count on this.
#[test]
fn there_is_one_glyph_for_each_character() {
    let ctx = context();
    let long = "שלום עולם, abc مرحبا بالعالم 12 و٣٤ def ".repeat(6);
    for text in [TEXT, "שלום", "مرحبا بالعالم", "שָׁלוֹם עולם", &long] {
        let font = egui::FontId::proportional(13.);
        let g = ctx.fonts_mut(|f| f.layout(text.to_owned(), font, Color32::WHITE, 200.));
        let glyphs: usize = g.rows.iter().map(|r| r.glyphs.len()).sum();
        assert_eq!(glyphs, text.chars().count(), "{text}");
        assert_eq!(g.end().index.0, glyphs);
        assert!(lines(&g).iter().all(Option::is_some));
    }
}

#[test]
fn other_text_is_left_alone() {
    let ctx = context();
    for text in ["plain", "naïve — 你好 🚀 Привет"] {
        assert!(lines(&galley(&ctx, text)).is_empty());
    }
    let g = galley(&ctx, "one\nשלום");
    let found = lines(&g);
    assert!(found[0].is_none() && found[1].is_some());
}

#[test]
fn a_selection_and_the_pointer_follow_the_characters() {
    let g = galley(&context(), TEXT);
    let line = lines(&g).remove(0).expect("a line");
    // "שלום" is painted after "עולם".
    let (first, second) = (spans(&g, 0, 4, 8), spans(&g, 0, 9, 13));
    assert_eq!((first.len(), second.len()), (1, 1));
    assert!(first[0].min > second[0].max);
    // From the Latin text into the first word: two parts.
    assert_eq!(spans(&g, 0, 0, 8).len(), 2);

    for (c, p) in line.places.iter().enumerate() {
        let x = line.point(p.shown.min + p.shown.span() * 0.25);
        let at = g.cursor_from_pos(vec2(x, 1.)).index.0;
        // The left part of a right-to-left character is after it.
        assert_eq!(at, c + usize::from(p.rtl), "{c}");
    }
}

#[test]
fn the_caret_is_after_the_character_before_it() {
    let g = galley(&context(), TEXT);
    let line = lines(&g).remove(0).expect("a line");
    let caret = |c: usize| line.caret(g.pos_from_cursor(egui::text::CCursor::new(c)).left());
    assert_eq!(caret(2), Some(line.places[1].shown.max));
    assert_eq!(caret(6), Some(line.places[5].shown.min));
}

/// egui's own selection of the first word ends up behind that word.
#[test]
fn a_selected_label_is_painted_in_place() {
    let ctx = context();
    let mut g = galley(&ctx, TEXT);
    let range =
        egui::text::CCursorRange::two(egui::text::CCursor::new(4), egui::text::CCursor::new(8));
    let visuals = ctx.global_style().visuals.clone();
    egui::text_selection::visuals::paint_text_selection(&mut g, &visuals, &range, None);
    let want = spans(&g, 0, 4, 8)[0];
    let mut shape = Shape::galley(Pos2::ZERO, g, Color32::WHITE);
    let mut plugin = Bidi::default();
    plugin.shape(&mut shape, Rect::EVERYTHING, visuals.selection.stroke.color);
    let Shape::Text(text) = shape else {
        panic!("text")
    };
    let v = &text.galley.rows[0].row.visuals;
    let at = v.glyph_index_start;
    let xs = v.mesh.indices[at..at + 6]
        .iter()
        .map(|i| v.mesh.vertices[*i as usize].pos.x);
    assert!((xs.clone().fold(f32::INFINITY, f32::min) - want.min).abs() < 0.01);
    assert!((xs.fold(0., f32::max) - want.max).abs() < 0.01);
}
