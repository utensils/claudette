use super::*;
use crate::terminal::Terminals;
use egui::TextureId;

struct Frame {
    shapes: Vec<egui::epaint::ClippedShape>,
    uploaded: Vec<TextureId>,
    freed: Vec<TextureId>,
}

fn frame(ctx: &egui::Context, pane: &mut TerminalPane) -> Frame {
    let theme = crate::theme::ThemeRegistry::load().get("dark");
    pane.engine.refresh(&mut pane.grid);
    let mut out = ctx.run_ui(Default::default(), |ui| {
        let m = cell_metrics(11., 8., 16., 1., 1.);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(640., 384.));
        paint(ui, &theme, pane, rect, Pos2::ZERO, m, true, &[], None);
    });
    let uploaded = out
        .textures_delta
        .set
        .keys()
        .copied()
        .filter(|id| *id != TextureId::default())
        .collect();
    let freed = out.textures_delta.free.drain().collect();
    out.textures_delta.clear();
    Frame {
        shapes: out.shapes,
        uploaded,
        freed,
    }
}

fn with_terminal(test: impl FnOnce(&egui::Context, &mut TerminalPane)) {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    let mut terminals = Terminals::default();
    let id = terminals
        .open_transcript(&ctx, &uuid::Uuid::new_v4().to_string(), 1)
        .unwrap();
    test(&ctx, terminals.panes.get_mut(&id).unwrap());
}

#[test]
fn each_image_uploads_once_for_all_its_placements_and_stays_cached_until_changed() {
    with_terminal(|ctx, pane| {
        pane.engine.feed(
            b"\x1b_Ga=T,f=24,s=2,v=1,i=7,c=3,r=1;/wAAAP8A\x1b\\\x1b_Ga=p,i=7,p=2,c=3,r=1;\x1b\\",
        );
        let out = frame(ctx, pane);
        let ids = out.uploaded;
        assert_eq!(ids.len(), 1);
        assert_eq!(
            out.shapes
                .iter()
                .filter(|s| s.shape.texture_id() == ids[0])
                .count(),
            2
        );
        assert!(frame(ctx, pane).uploaded.is_empty());
        pane.engine
            .feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=7,c=3,r=1;AAD/\x1b\\");
        let changed = frame(ctx, pane);
        assert_eq!(changed.uploaded.len(), 1);
        assert!(changed.freed.contains(&ids[0]));
        pane.engine.feed(b"\x1b_Ga=d,d=I,i=7;\x1b\\");
        assert!(frame(ctx, pane).freed.contains(&changed.uploaded[0]));
    })
}

#[test]
fn kitty_z_order_straddles_backgrounds_and_text_and_breaks_ties_by_image_id() {
    with_terminal(|ctx, pane| {
        pane.engine.feed(b"\x1b[48;2;123;45;67mX\x1b[0m\r");
        for (id, z) in [(7, 50), (3, 1), (2, 1), (6, -1), (8, -1073741825)] {
            pane.engine.feed(
                format!("\x1b_Ga=T,f=24,s=1,v=1,i={id},z={z},C=1,c=2,r=1;AQID\x1b\\").as_bytes(),
            );
        }
        let out = frame(ctx, pane);
        let order: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Mesh(m) => pane
                    .textures
                    .iter()
                    .find(|(_, c)| c.texture.as_ref().is_some_and(|t| t.id() == m.texture_id))
                    .map(|(&id, _)| id),
                Shape::Rect(r) if r.fill == Color32::from_rgb(123, 45, 67) => Some(10),
                Shape::Text(_) => Some(11),
                _ => None,
            })
            .collect();
        assert_eq!(order, [8, 10, 6, 11, 2, 3, 7]);
    })
}

#[test]
fn magnified_crop_never_samples_the_neighbouring_texel() {
    with_terminal(|ctx, pane| {
        pane.engine
            .feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=7,x=1,w=1,c=4,r=2;/wAAAP8A\x1b\\");
        let out = frame(ctx, pane);
        let id = out.uploaded[0];
        let mesh = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Mesh(m) if m.texture_id == id => Some(m),
                _ => None,
            })
            .unwrap();
        assert!(
            mesh.vertices.iter().all(|v| v.uv.x >= 0.75),
            "linear filtering must stay within the green pixel"
        );
    })
}

#[test]
fn unicode_placeholders_follow_their_cells_and_preserve_the_original_palette_index() {
    with_terminal(|ctx, pane| {
        let ph = '\u{10eeee}';
        // A palette colour is the ID, not the actual RGB value of that colour.
        // Cells without column marks continue the row from the previous cell.
        pane.engine.feed(
            format!(
                "\x1b_Ga=T,U=1,i=42,p=10,c=4,r=2,s=2,v=1,f=24;/wAAAP8A\x1b\\\x1b[H\
             \x1b[38;5;42;58;2;0;0;10m{ph}\u{305}{ph}{ph}{ph}\r\n\
             {ph}\u{30d}{ph}{ph}{ph}\x1b[0m"
            )
            .as_bytes(),
        );
        let out = frame(ctx, pane);
        assert_eq!(out.uploaded.len(), 1);
        let id = out.uploaded[0];
        let images = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Mesh(m) if m.texture_id == id => Some(m),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(images.len(), 2);
        // 2:1 image centred within a 32x32 grid. The row break is
        // inside the image, so each run paints a different half.
        assert_eq!(
            images[0].calc_bounds(),
            Rect::from_min_max(pos2(0., 8.), pos2(32., 16.))
        );
        assert_eq!(
            images[1].calc_bounds(),
            Rect::from_min_max(pos2(0., 16.), pos2(32., 24.))
        );
        assert!(!pane.grid.lines().join("").contains(ph));
        pane.engine.feed(b"\x1b[2J");
        assert!(frame(ctx, pane).freed.contains(&id));
    })
}

#[test]
fn virtual_image_id_can_include_a_high_byte_and_only_matches_its_placement() {
    with_terminal(|ctx, pane| {
        let ph = '\u{10eeee}';
        let id = 0x02030405;
        pane.engine.feed(
            format!(
                "\x1b_Ga=T,U=1,i={id},p=9,c=2,r=1,s=1,v=1,f=24;/wAA\x1b\\\x1b[H\
             \x1b[38;2;3;4;5;58;5;9m{ph}\u{305}\u{305}\u{30e}{ph}\
             \x1b[58;5;8m{ph}\u{305}\u{305}\u{30e}{ph}\x1b[0m"
            )
            .as_bytes(),
        );
        let out = frame(ctx, pane);
        assert_eq!(out.uploaded.len(), 1);
        let imgs: Vec<_> = out
            .shapes
            .iter()
            .filter(|s| s.shape.texture_id() == out.uploaded[0])
            .collect();
        assert_eq!(imgs.len(), 1);
        assert_eq!(
            imgs[0].shape.visual_bounding_rect(),
            Rect::from_min_size(Pos2::ZERO, vec2(16., 16.))
        );
    })
}
