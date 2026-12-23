use super::*;

#[test]
fn unrelated_graphics_changes_keep_reflowed_columns_and_respect_named_moves() {
    let mut e = engine(142, 50);
    let size = e.size();
    let mut grid = RenderGrid::default();
    let mut placements = |e: &mut GhosttyEngine| {
        e.refresh(&mut grid);
        let mut out = Vec::new();
        e.kitty_placements(&grid, &mut |_, _, _| false, &mut out);
        let mut positions: Vec<_> = out
            .into_iter()
            .map(|p| (p.image_id, p.viewport_row, p.viewport_col))
            .collect();
        positions.sort();
        positions
    };
    for (id, col) in [(1, 1), (2, 22), (3, 43)] {
        e.feed(
            format!("\x1b[2;{col}H\x1b_Ga=T,i={id},f=24,s=1,v=1,c=18,r=8,C=1;/wAA\x1b\\")
                .as_bytes(),
        );
    }
    // The same pixel buffer can also be placed more than once.
    e.feed(b"\x1b[12;12H\x1b_Ga=p,i=1,p=7,c=9,r=4,C=1;\x1b\\");
    e.feed(b"\x1b[12;34H\x1b_Ga=p,i=1,p=8,c=9,r=4,C=1;\x1b\\");
    e.feed(b"\x1b[25;1Hbelow");
    let initial = placements(&mut e);
    assert_eq!(
        initial,
        [(1, 1, 0), (1, 11, 11), (1, 11, 33), (2, 1, 21), (3, 1, 42)]
    );
    e.resize(GridSize {
        cols: 68,
        rows: 31,
        ..size
    });
    assert_eq!(placements(&mut e), initial);
    e.feed(b"\x1b_Ga=d,d=I,i=2;\x1b\\");
    let kept = [(1, 1, 0), (1, 11, 11), (1, 11, 33), (3, 1, 42)];
    assert_eq!(placements(&mut e), kept, "deleting the middle image");
    // A pixel replacement keeps the placements of that image alive.
    e.feed(b"\x1b_Ga=t,i=1,f=24,s=1,v=1;AP8A\x1b\\");
    assert_eq!(placements(&mut e), kept, "replacing the image in place");
    e.resize(size);
    assert_eq!(placements(&mut e), kept, "restoring the window");
    e.feed(b"\x1b[12;51H\x1b_Ga=p,i=1,p=8,c=9,r=4,C=1;\x1b\\");
    assert_eq!(
        placements(&mut e),
        [(1, 1, 0), (1, 11, 11), (1, 11, 50), (3, 1, 42)]
    );
}

#[test]
fn kitty_blank_row_images_do_not_collapse_after_a_split_and_resize() {
    let mut e = engine(76, 39);
    let mut grid = RenderGrid::default();
    e.feed(b"\x1b[Hbefore\r\n");
    for (id, col) in [(1, 1), (2, 22), (3, 43)] {
        e.feed(
            format!("\x1b[2;{col}H\x1b_Ga=T,i={id},f=24,s=1,v=1,c=18,r=8,C=1;/wAA\x1b\\")
                .as_bytes(),
        );
    }
    e.feed(b"\x1b[11;1Hafter\x1b[24;1H");
    let mut positions = |e: &mut GhosttyEngine| {
        e.refresh(&mut grid);
        let mut out = Vec::new();
        e.kitty_placements(&grid, &mut |_, _, _| false, &mut out);
        out.sort_by_key(|p| p.image_id);
        out.into_iter()
            .map(|p| (p.image_id, p.viewport_row, p.viewport_col))
            .collect::<Vec<_>>()
    };
    let original = positions(&mut e);
    assert_eq!(original, [(1, 1, 0), (2, 1, 21), (3, 1, 42)]);
    let size = e.size();
    e.resize(GridSize { cols: 36, ..size });
    let split = positions(&mut e);
    e.resize(size);
    assert_eq!(positions(&mut e), original, "split was {split:?}");
    // An actual placement update takes priority over the saved column.
    e.feed(b"\x1b_Ga=d,d=i,i=3;\x1b\\\x1b[2;28H\x1b_Ga=p,i=3,c=18,r=8,C=1;\x1b\\");
    assert_eq!(positions(&mut e), [(1, 1, 0), (2, 1, 21), (3, 1, 27)]);
}

#[test]
fn chunked_png_is_decoded_after_the_last_chunk_and_retains_alpha() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let mut e = engine(30, 8);
    e.feed(b"\x1b_Gi=87,a=q,s=1,v=1,f=24;/wAA\x1b\\");
    assert_eq!(e.take_replies(), b"\x1b_Gi=87;OK\x1b\\");
    let mut png = Vec::new();
    let expected = [31, 22, 10, 255, 12, 222, 64, 113];
    {
        let mut enc = png::Encoder::new(&mut png, 2, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&expected)
            .unwrap();
    }
    let payload = STANDARD.encode(&png);
    let (first, last) = payload.split_at(16);
    let grid = RenderGrid::default();
    let mut images = Vec::new();
    e.feed(format!("\x1b_Ga=T,i=8,f=100,m=1;{first}\x1b\\").as_bytes());
    e.kitty_placements(&grid, &mut |_, _, _| true, &mut images);
    assert!(images.is_empty());
    for chunk in format!("\x1b_Gm=0;{last}\x1b\\").as_bytes().chunks(7) {
        e.feed(chunk);
    }
    e.kitty_placements(&grid, &mut |_, _, _| true, &mut images);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].rgba.as_deref(), Some(expected.as_slice()));
    e.feed(b"\x1b[?1049h");
    e.kitty_placements(&grid, &mut |_, _, _| true, &mut images);
    assert!(images.is_empty());
    e.feed(b"\x1b[?1049l");
    e.kitty_placements(&grid, &mut |_, _, _| true, &mut images);
    assert_eq!(images[0].rgba.as_deref(), Some(expected.as_slice()));
}

#[test]
fn invalid_png_does_not_paint_or_block_the_next_image() {
    let mut e = engine(10, 4);
    e.feed(b"\x1b_Ga=T,i=1,f=100;YWJj\x1b\\\x1b_Ga=T,i=2,f=24,s=1,v=1;AP8A\x1b\\");
    let mut images = Vec::new();
    e.kitty_placements(&RenderGrid::default(), &mut |_, _, _| true, &mut images);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].image_id, 2);
    assert_eq!(images[0].rgba.as_deref(), Some([0, 255, 0, 255].as_slice()));
}
