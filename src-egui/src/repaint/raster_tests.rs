use egui::epaint::Mesh;
use egui::{Pos2, pos2, vec2};

use super::*;

const WHITE: TextureId = TextureId::Managed(0);

fn rasterizer() -> Rasterizer {
    let mut r = Rasterizer::default();
    // A white texel in the corner, like the font atlas, and a 2x2 glyph.
    let mut atlas = ColorImage::filled([8, 8], Color32::TRANSPARENT);
    atlas.pixels_mut()[0] = Color32::WHITE;
    for (at, gray) in [(36, 255), (37, 128), (44, 64), (45, 0)] {
        atlas.pixels_mut()[at] = Color32::from_rgba_premultiplied(gray, gray, gray, gray);
    }
    r.set_texture(WHITE, ImageDelta::full(atlas, TextureOptions::LINEAR));
    r
}

/// A square black picture with `mesh` on it.
struct Picture(i32, Vec<u32>);

fn at(p: &Picture, x: i32, y: i32) -> [u8; 3] {
    let [_, r, g, b] = p.1[(y * p.0 + x) as usize].to_be_bytes();
    [r, g, b]
}

fn paint_with(raster: &Rasterizer, size: i32, scale: f32, mesh: &Mesh) -> Picture {
    let mut data = vec![0xff00_0000; (size * size) as usize];
    let mut out = Pixels {
        width: size,
        height: size,
        data: &mut data,
    };
    let clip = out.bounds();
    raster.mesh(&mut out, clip, scale, mesh);
    Picture(size, data)
}

fn paint(size: i32, scale: f32, mesh: &Mesh) -> Picture {
    paint_with(&rasterizer(), size, scale, mesh)
}

#[test]
fn two_triangles_share_an_edge_without_a_gap_or_an_overlap() {
    // Half transparent, so a pixel painted twice or not at all shows.
    let color = Color32::from_rgba_premultiplied(100, 0, 0, 128);
    let corners = [
        pos2(3.3, 2.1),
        pos2(27.9, 5.2),
        pos2(24.4, 28.7),
        pos2(1.2, 22.5),
    ];
    let mut mesh = Mesh::default();
    for p in corners {
        mesh.colored_vertex(p, color);
    }
    // One of them turns the other way round.
    mesh.indices = vec![0, 1, 2, 0, 3, 2];
    let out = paint(32, 1.0, &mesh);
    let painted: Vec<_> = out.1.iter().filter(|p| **p != 0xff00_0000).collect();
    assert!(painted.iter().all(|p| **p == 0xff64_0000));
    // Within a pixel along the outline of the exact area.
    let area: f32 = (0..4)
        .map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            a.x * b.y - a.y * b.x
        })
        .sum::<f32>()
        / 2.0;
    assert!(
        (painted.len() as f32 - area).abs() < 12.0,
        "{area} {}",
        painted.len()
    );
}

#[test]
fn a_glyph_on_the_pixel_grid_is_copied_texel_by_texel() {
    let mut mesh = Mesh::default();
    let uv = Rect::from_min_size(pos2(0.5, 0.5), vec2(0.25, 0.25));
    mesh.add_rect_with_uv(
        Rect::from_min_size(pos2(8.0, 4.0), vec2(1.0, 1.0)),
        uv,
        Color32::from_rgb(200, 100, 50),
    );
    let out = paint(32, 2.0, &mesh);
    assert_eq!(at(&out, 16, 8), [200, 100, 50]);
    assert_eq!(at(&out, 17, 8), [100, 50, 25]);
    assert_eq!(at(&out, 16, 9), [50, 25, 13]);
    assert_eq!(at(&out, 17, 9), [0, 0, 0]);
    assert_eq!(at(&out, 15, 8), [0, 0, 0]);
    assert_eq!(at(&out, 18, 8), [0, 0, 0]);
}

#[test]
fn a_stretched_picture_is_sampled_between_texels() {
    let mut r = rasterizer();
    let id = TextureId::Managed(3);
    let image = ColorImage::new([2, 1], vec![Color32::BLACK, Color32::WHITE]);
    r.set_texture(id, ImageDelta::full(image, TextureOptions::LINEAR));
    let mut mesh = Mesh::with_texture(id);
    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    mesh.add_rect_with_uv(
        Rect::from_min_size(Pos2::ZERO, vec2(8.0, 2.0)),
        whole,
        Color32::WHITE,
    );
    let out = paint_with(&r, 8, 1.0, &mesh);
    let row: Vec<u8> = (0..8).map(|x| at(&out, x, 1)[0]).collect();
    assert_eq!(row, [0, 0, 32, 96, 159, 223, 255, 255]);
}

#[test]
fn a_gradient_runs_evenly_from_corner_to_corner() {
    let mut mesh = Mesh::default();
    for (x, y, gray) in [
        (0.0, 0.0, 0),
        (64.0, 0.0, 255),
        (0.0, 64.0, 0),
        (64.0, 64.0, 255),
    ] {
        mesh.colored_vertex(pos2(x, y), Color32::from_gray(gray));
    }
    mesh.indices = vec![0, 1, 2, 2, 1, 3];
    let out = paint(64, 1.0, &mesh);
    for y in 0..64 {
        for x in 0..64 {
            let want = (x as f32 + 0.5) / 64.0 * 255.0;
            let got = f32::from(at(&out, x, y)[0]);
            assert!((got - want).abs() <= 1.0, "{x},{y}: {got} for {want}");
        }
    }
}

#[test]
fn a_scrolled_pane_moves_in_either_direction() {
    for by in [[0, 3], [0, -3], [2, 0], [-2, 1]] {
        let mut data: Vec<u32> = (0..100).collect();
        let mut p = Pixels {
            width: 10,
            height: 10,
            data: &mut data,
        };
        let area = PxRect::new(2, 3, 8, 7);
        p.shift(area, by);
        for y in 0..10 {
            for x in 0..10 {
                let inside = area.contains(PxRect::new(x, y, x + 1, y + 1));
                let from = if inside {
                    [x - by[0], y - by[1]]
                } else {
                    [x, y]
                };
                assert_eq!(
                    p.data[(y * 10 + x) as usize],
                    (from[1] * 10 + from[0]) as u32
                );
            }
        }
    }
}

#[test]
fn new_glyphs_land_in_their_part_of_the_atlas() {
    let mut r = rasterizer();
    let patch = ColorImage::filled([2, 2], Color32::RED);
    r.set_texture(
        WHITE,
        ImageDelta::partial([6, 6], patch, TextureOptions::LINEAR),
    );
    let texture = &r.textures[&WHITE];
    let red = |x: usize, y: usize| texture.image.pixels()[y * 8 + x] == Color32::RED;
    assert!(red(6, 6) && red(7, 7) && !red(5, 6) && !red(6, 5));
}
