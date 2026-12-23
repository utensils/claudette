//! Kitty graphics. Ghostty owns the image storage and scrollback pins.
//! Only visible images have a GPU texture, shared by all of their placements.

use super::TerminalPane;
use super::engine::ImagePlacement;
use super::widget::Metrics;
use egui::{Color32, Painter, Pos2, Rect, TextureHandle, TextureOptions, Ui, pos2, vec2};

pub(super) struct CachedImage {
    generation: u64,
    visible: bool,
    // Keep a generation stamp even for oversized images. Otherwise they
    // would be expanded to RGBA and rejected again on every frame.
    pub(super) texture: Option<TextureHandle>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layer {
    BelowBackground,
    BelowText,
    AboveText,
}

impl Layer {
    // The same three passes as Ghostty's renderer/image.zig.
    fn for_z(z: i32) -> Self {
        if z < i32::MIN / 2 {
            Self::BelowBackground
        } else if z < 0 {
            Self::BelowText
        } else {
            Self::AboveText
        }
    }
}

pub(super) fn prepare(ui: &Ui, pane: &mut TerminalPane) {
    let reported = ui.input(|i| i.max_texture_side);
    let max_side = if reported > 0 { reported } else { 2048 };
    let cache = &mut pane.textures;
    for cached in cache.values_mut() {
        cached.visible = false;
    }
    let mut needed = |id, generation, [width, height]: [u32; 2]| {
        if let Some(cached) = cache.get_mut(&id)
            && cached.generation == generation
        {
            cached.visible = true;
            return false;
        }
        // Reserve here, before collecting pixel data, so ten placements
        // of the same large PNG still make just one copy.
        cache.insert(
            id,
            CachedImage {
                generation,
                visible: true,
                texture: None,
            },
        );
        if width == 0 || height == 0 || width as usize > max_side || height as usize > max_side {
            tracing::warn!(
                target: "claudette::terminal", width, height, max_side,
                "skipping Kitty image exceeding GPU texture limit"
            );
            return false;
        }
        true
    };
    pane.engine
        .kitty_placements(&pane.grid, &mut needed, &mut pane.placements);
    cache.retain(|_, cached| cached.visible);
    for p in &mut pane.placements {
        if let Some(rgba) = p.rgba.take()
            && let Some(cached) = cache.get_mut(&p.image_id)
            && cached.generation == p.image_generation
        {
            let size = [p.width as usize, p.height as usize];
            cached.texture = Some(ui.ctx().load_texture(
                format!("kitty-{}-{}", pane.id, p.image_id),
                egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                TextureOptions::LINEAR,
            ));
        }
    }
    // The placement iterator is in storage order, not painter order.
    pane.placements.sort_unstable_by_key(|p| (p.z, p.image_id));
}

// The sampler clamps to the texture boundary, not to an interior crop.
// Stop at the centre of each exposed edge texel when scaling up.
fn uv_axis(start: u32, length: u32, total: u32, dest: u32) -> (f32, f32) {
    let end = start.saturating_add(length).min(total);
    let inset = if dest > length { 0.5 } else { 0.0 };
    let lo = start as f32 + if start > 0 { inset } else { 0.0 };
    let hi = end as f32 - if end < total { inset } else { 0.0 };
    (lo / total as f32, hi / total as f32)
}

fn source_uv(p: &ImagePlacement) -> Rect {
    let [sx, sy, sw, sh] = p.source;
    let (left, right) = uv_axis(sx, sw, p.width, p.pixel_width);
    let (top, bottom) = uv_axis(sy, sh, p.height, p.pixel_height);
    Rect::from_min_max(pos2(left, top), pos2(right, bottom))
}

/// Map a run to a slice of the full, aspect-fitted image. Clipping in
/// destination space keeps neighbouring rows continuous even at fractional zoom.
fn fragment_rects(
    p: &ImagePlacement,
    fragment: super::placeholders::Fragment,
    min: Pos2,
    m: Metrics,
) -> Option<(Rect, Rect)> {
    let cell = vec2(m.cell_w, m.cell_h);
    let run = fragment.run;
    let grid = vec2(fragment.columns as f32, fragment.rows as f32) * cell;
    let source = vec2(p.width as f32, p.height as f32);
    let scale = (grid.x / source.x).min(grid.y / source.y);
    let centre = min - vec2(run.col as f32, run.row as f32) * cell + grid * 0.5;
    let full = Rect::from_center_size(centre, source * scale);
    let visible = full.intersect(Rect::from_min_size(
        min,
        vec2(run.len as f32 * m.cell_w, m.cell_h),
    ));
    if !visible.is_positive() {
        return None;
    }
    let uv = |point: Pos2| ((point - full.min) / full.size()).to_pos2();
    Some((
        visible,
        Rect::from_min_max(uv(visible.min), uv(visible.max)),
    ))
}

pub(super) fn paint(
    painter: &Painter,
    pane: &TerminalPane,
    origin: Pos2,
    m: Metrics,
    layer: Layer,
) {
    for p in &pane.placements {
        if Layer::for_z(p.z) != layer || p.source[2] == 0 || p.source[3] == 0 {
            continue;
        }
        let Some(tex) = pane
            .textures
            .get(&p.image_id)
            .and_then(|cached| cached.texture.as_ref())
        else {
            continue;
        };
        let min = pos2(
            origin.x + p.viewport_col as f32 * m.cell_w + p.x_offset_px as f32 / m.ppp,
            origin.y + p.viewport_row as f32 * m.cell_h + p.y_offset_px as f32 / m.ppp,
        );
        let (dst, uv) = if let Some(fragment) = p.fragment {
            let Some(rects) = fragment_rects(p, fragment, min, m) else {
                continue;
            };
            rects
        } else {
            let size = vec2(p.pixel_width as f32, p.pixel_height as f32) / m.ppp;
            (Rect::from_min_size(min, size), source_uv(p))
        };
        painter.image(tex.id(), dst, uv, Color32::WHITE);
    }
}
