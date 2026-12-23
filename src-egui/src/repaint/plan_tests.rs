use std::sync::Arc;

use egui::epaint::{CircleShape, ClippedShape, Mesh, RectShape, Shape, TextShape};
use egui::{Color32, Pos2, Rect, Stroke, StrokeKind, TextureId, pos2, vec2};

use super::super::item::{Builder, Item, Outline, Textures};
use super::*;

const SCREEN: PxRect = PxRect::new(0, 0, 1000, 800);

struct Frames {
    scale: f32,
    textures: Textures,
    unique: u64,
}

impl Frames {
    fn at(scale: f32) -> Self {
        Self {
            scale,
            textures: Textures::default(),
            unique: 0,
        }
    }

    fn items(&mut self, shapes: Vec<ClippedShape>) -> Vec<Item> {
        let mut out = Vec::new();
        Builder {
            pixels_per_point: self.scale,
            screen: SCREEN,
            textures: &self.textures,
            outline: &mut Outline::new(self.scale),
            unique: &mut self.unique,
        }
        .build(shapes, &mut out);
        out
    }

    fn plan(&mut self, old: Vec<ClippedShape>, new: Vec<ClippedShape>) -> Plan {
        let (old, new) = (self.items(old), self.items(new));
        plan(&old, &new, SCREEN, true)
    }
}

fn whole() -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0))
}

fn block(clip: Rect, x: f32, y: f32, w: f32, h: f32, gray: u8) -> ClippedShape {
    let r = Rect::from_min_size(pos2(x, y), vec2(w, h));
    ClippedShape::new(clip, RectShape::filled(r, 0.0, Color32::from_gray(gray)))
}

/// A pane of 30 different rows over a background, scrolled by `offset`.
fn pane(offset: f32) -> Vec<ClippedShape> {
    let clip = Rect::from_min_max(pos2(200.0, 100.0), pos2(900.0, 700.0));
    let mut out = vec![block(whole(), 0.0, 0.0, 1000.0, 800.0, 10)];
    out.extend((0..60).map(|i| {
        let y = 100.0 + 20.0 * i as f32 - offset;
        block(clip, 210.0, y, 300.0 + i as f32, 14.0, 60 + i as u8)
    }));
    // The scroll bar stays in place.
    out.push(block(whole(), 890.0, 120.0, 8.0, 60.0, 200));
    out
}

fn covered(damage: &Damage, r: PxRect) -> bool {
    (r.y0..r.y1).all(|y| {
        (r.x0..r.x1).all(|x| {
            damage
                .rects()
                .iter()
                .any(|d| d.contains(PxRect::new(x, y, x + 1, y + 1)))
        })
    })
}

#[test]
fn an_identical_frame_changes_nothing() {
    let mut f = Frames::at(1.25);
    assert!(f.plan(pane(3.0), pane(3.0)).is_empty());
}

#[test]
fn a_moved_shape_damages_where_it_was_and_where_it_is() {
    let mut f = Frames::at(1.0);
    let frame = |x| {
        let mut out = pane(0.0);
        out.push(block(whole(), x, 740.0, 10.0, 10.0, 255));
        out
    };
    let plan = f.plan(frame(20.0), frame(600.0));
    assert!(plan.shifts.is_empty());
    assert!(covered(&plan.damage, PxRect::new(20, 740, 30, 750)));
    assert!(covered(&plan.damage, PxRect::new(600, 740, 610, 750)));
    assert!(plan.damage.area() < 1000, "{:?}", plan.damage);
}

#[test]
fn an_inserted_shape_does_not_damage_the_ones_after_it() {
    let mut f = Frames::at(1.0);
    let mut new = pane(0.0);
    new.insert(3, block(whole(), 50.0, 50.0, 40.0, 40.0, 90));
    let plan = f.plan(pane(0.0), new);
    assert!(covered(&plan.damage, PxRect::new(50, 50, 90, 90)));
    assert!(plan.damage.area() < 45 * 45, "{:?}", plan.damage);
}

#[test]
fn shapes_that_swap_order_are_painted_again() {
    let mut f = Frames::at(1.0);
    let (a, b) = (
        block(whole(), 100.0, 100.0, 50.0, 50.0, 20),
        block(whole(), 120.0, 120.0, 50.0, 50.0, 220),
    );
    let plan = f.plan(vec![a.clone(), b.clone()], vec![b, a]);
    assert!(covered(&plan.damage, PxRect::new(120, 120, 150, 150)));
}

#[test]
fn a_scroll_moves_the_pane_and_paints_the_edge_and_the_bar() {
    for (scale, offset, by) in [(1.0, 14.0, -14), (1.0, -7.0, 7), (0.5, 40.0, -20)] {
        let mut f = Frames::at(scale);
        let plan = f.plan(pane(100.0), pane(100.0 + offset));
        assert_eq!(plan.shifts.len(), 1, "{scale} {offset}: {plan:?}");
        let shift = plan.shifts[0];
        assert_eq!(shift.by, [0, by]);
        let px = |v: f32| (v * scale) as i32;
        let area = PxRect::new(px(200.0), px(100.0), px(900.0), px(700.0));
        assert!(area.contains(shift.area) && area.contains(shift.area.translate([0, -by])));
        // What came into view, and the bar with the copy of it that moved.
        area.minus(shift.area, |edge| assert!(covered(&plan.damage, edge)));
        let bar = PxRect::new(px(890.0), px(120.0), px(898.0), px(180.0));
        assert!(covered(&plan.damage, bar));
        let moved = bar.translate([0, by]).intersect(shift.area);
        assert!(covered(&plan.damage, moved));
        assert!(plan.damage.area() * 4 < area.area(), "{:?}", plan.damage);
    }
}

#[test]
fn a_popup_over_a_scrolling_pane_stays_whole() {
    let mut f = Frames::at(1.0);
    let frame = |offset| {
        let mut out = pane(offset);
        out.push(block(whole(), 400.0, 300.0, 200.0, 100.0, 240));
        out
    };
    let plan = f.plan(frame(0.0), frame(30.0));
    let popup = PxRect::new(400, 300, 600, 400);
    for r in [popup, popup.translate([0, -30])] {
        let moved = plan.shifts.iter().any(|s| !s.area.intersect(r).is_empty());
        assert!(!moved || covered(&plan.damage, r), "{plan:?}");
    }
}

#[test]
fn a_row_that_changed_while_scrolling_is_painted() {
    let mut f = Frames::at(1.0);
    let mut new = pane(14.0);
    // Row 10: other colour, same place.
    new[11] = block(new[11].clip_rect, 210.0, 286.0, 310.0, 14.0, 255);
    let plan = f.plan(pane(0.0), new);
    assert_eq!(plan.shifts.len(), 1);
    assert!(covered(&plan.damage, PxRect::new(210, 286, 520, 300)));
}

#[test]
fn a_scroll_by_part_of_a_pixel_is_painted_again() {
    let mut f = Frames::at(1.0);
    let dots = |y: f32| {
        (0..40)
            .map(|i| {
                let at = pos2(100.0 + 20.0 * i as f32, 300.0 + y);
                let c = CircleShape::filled(at, 5.0 + 0.1 * i as f32, Color32::WHITE);
                ClippedShape::new(whole(), c)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        f.plan(dots(0.0), dots(60.0)).shifts.len(),
        0,
        "not worth it"
    );
    let plan = f.plan(dots(0.0), dots(0.5));
    assert!(plan.shifts.is_empty());
    assert!(covered(&plan.damage, PxRect::new(96, 296, 104, 304)));
}

#[test]
fn a_replaced_picture_counts_as_a_change() {
    let id = TextureId::Managed(7);
    let picture = || {
        let mut mesh = Mesh::with_texture(id);
        mesh.add_rect_with_uv(
            Rect::from_min_size(pos2(10.0, 10.0), vec2(50.0, 50.0)),
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        vec![ClippedShape::new(whole(), Shape::Mesh(Arc::new(mesh)))]
    };
    let mut f = Frames::at(1.0);
    let old = f.items(picture());
    let same = f.items(picture());
    assert!(plan(&old, &same, SCREEN, true).is_empty());
    f.textures.changed(id, false);
    let new = f.items(picture());
    let plan = plan(&old, &new, SCREEN, true);
    assert!(covered(&plan.damage, PxRect::new(10, 10, 60, 60)));
}

/// Small discs are pictures in the font atlas, which a theme can redraw.
#[test]
fn a_rebuilt_font_atlas_changes_dots_but_new_glyphs_do_not() {
    let dot = |fill, stroke| {
        let shape = CircleShape {
            center: pos2(20.0, 20.0),
            radius: 3.0,
            fill,
            stroke,
        };
        vec![ClippedShape::new(whole(), shape)]
    };
    let ring = Stroke::new(1.5, Color32::RED);
    for (fill, stroke, changes) in [
        (Color32::RED, Stroke::NONE, true),
        (Color32::TRANSPARENT, ring, false),
    ] {
        let mut f = Frames::at(1.0);
        let old = f.items(dot(fill, stroke));
        f.textures.changed(TextureId::default(), false);
        let same = f.items(dot(fill, stroke));
        assert!(plan(&old, &same, SCREEN, true).is_empty());
        f.textures.changed(TextureId::default(), true);
        let new = f.items(dot(fill, stroke));
        assert_eq!(plan(&old, &new, SCREEN, true).is_empty(), !changes);
    }
}

#[test]
fn rows_of_text_keep_their_look_while_they_move() {
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(1.25);
    let mut rows = Vec::new();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        rows = (0..40)
            .map(|i| {
                ui.painter().layout_no_wrap(
                    format!("row number {i}"),
                    egui::FontId::monospace(13.0),
                    Color32::WHITE,
                )
            })
            .collect();
    });
    output.textures_delta.clear();
    let clip = Rect::from_min_max(pos2(80.0, 80.0), pos2(720.0, 560.0));
    let frame = |offset: i32| {
        rows.iter()
            .enumerate()
            .map(|(i, galley)| {
                // As a scroll area places them: rounded to 1/32 of a point.
                let y = (100.0 + (20 * i as i32 - offset) as f32 / 1.25 * 32.0).round() / 32.0;
                let t = TextShape::new(pos2(90.0, y + 97.0), galley.clone(), Color32::WHITE);
                ClippedShape::new(clip, t)
            })
            .collect::<Vec<_>>()
    };
    let mut f = Frames::at(1.25);
    for offset in 1..20 {
        let plan = f.plan(frame(0), frame(offset));
        assert_eq!(plan.shifts.len(), 1, "{offset}");
        assert_eq!(plan.shifts[0].by, [0, -offset]);
    }
}

#[test]
fn a_border_is_not_taken_for_flat_colour() {
    let mut f = Frames::at(1.0);
    let r = Rect::from_min_size(pos2(100.0, 100.0), vec2(200.0, 100.0));
    let border = RectShape::new(
        r,
        6.0,
        Color32::from_gray(40),
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Inside,
    );
    let items = f.items(vec![ClippedShape::new(whole(), border)]);
    assert!(items[0].hides(PxRect::new(110, 110, 290, 190)));
    assert!(!items[0].hides(PxRect::new(101, 101, 290, 190)));
    let clear = RectShape::filled(r, 0.0, Color32::from_black_alpha(100));
    let items = f.items(vec![ClippedShape::new(whole(), clear)]);
    assert!(!items[0].hides(PxRect::new(110, 110, 290, 190)));
}

#[test]
fn a_selection_is_damage_beyond_the_letters() {
    use egui::text::{CCursor, CCursorRange, CharIndex};
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    let font = egui::FontId::proportional(14.0);
    let plain = ctx.fonts_mut(|f| f.layout_no_wrap("some words".into(), font, Color32::WHITE));
    let mut selected = Arc::clone(&plain);
    let range = CCursorRange::two(CCursor::new(CharIndex(0)), CCursor::new(CharIndex(10)));
    let visuals = egui::Visuals::dark();
    egui::text_selection::visuals::paint_text_selection(&mut selected, &visuals, &range, None);
    let shape = |galley: &Arc<egui::Galley>| {
        let text = TextShape::new(pos2(100.0, 100.0), Arc::clone(galley), Color32::WHITE);
        vec![ClippedShape::new(whole(), text)]
    };
    let mut f = Frames::at(1.0);
    let plan = f.plan(shape(&plain), shape(&selected));
    let r = plain.rect.translate(vec2(100.0, 100.0));
    let row = PxRect::new(
        r.min.x.floor() as i32,
        r.min.y.floor() as i32,
        r.max.x.ceil() as i32,
        r.max.y.ceil() as i32,
    );
    assert!(covered(&plan.damage, row), "{:?} {row:?}", plan.damage);
}
