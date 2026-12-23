//! System text fallback for grapheme clusters none of the installed
//! egui faces can draw. Core Text uses the OS font cache, and egui keeps
//! the resulting atlas entry for each distinct cluster, family and size.
use egui::epaint::text::{GlyphBitmap, GlyphRasterizer, GlyphRasterizerRequest, RasterizedGlyph};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

/// The display's pixels per point, as `f32` bits.
static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

/// Follow the window to another display. The request for a glyph names only
/// its size in pixels, but Core Text spaces and sizes text by points.
pub fn set_scale(scale: f32) {
    SCALE.store(scale.to_bits(), Ordering::Relaxed);
}

pub fn install(ctx: &egui::Context) {
    ctx.add_glyph_rasterizer(GlyphRasterizer::new("claudette::system-glyph", rasterize));
}

fn rasterize(req: &GlyphRasterizerRequest<'_>) -> Option<RasterizedGlyph> {
    type Receiver =
        unsafe extern "C" fn(*mut c_void, *const u8, usize, usize, isize, isize, f32, bool);
    unsafe extern "C" {
        fn claudette_system_glyph(
            text: *const u8,
            length: usize,
            pixels: f32,
            scale: f32,
            result: *mut c_void,
            receive: Receiver,
        );
    }
    unsafe extern "C" fn receive(
        result: *mut c_void,
        rgba: *const u8,
        w: usize,
        h: usize,
        x: isize,
        y: isize,
        advance: f32,
        color: bool,
    ) {
        if rgba.is_null() || w == 0 || h == 0 || w > 1100 || h > 600 {
            return;
        }
        // SAFETY: Glyph.swift calls once, synchronously, while the RGBA
        // context and the unique mutable output slot below are live.
        let (bytes, slot) = unsafe {
            (
                std::slice::from_raw_parts(rgba, w * h * 4),
                &mut *result.cast::<Option<RasterizedGlyph>>(),
            )
        };
        *slot = Some(RasterizedGlyph {
            bitmap: GlyphBitmap {
                image: egui::ColorImage::from_rgba_premultiplied([w, h], bytes),
                offset_px: egui::vec2(x as f32, y as f32),
                is_color: color,
            },
            advance_px: advance,
        });
    }
    let mut result: Option<RasterizedGlyph> = None;
    // SAFETY: the bridge borrows UTF-8 for the duration of this call.
    // It only writes to result by passing it to the typed callback.
    unsafe {
        claudette_system_glyph(
            req.cluster.as_ptr(),
            req.cluster.len(),
            req.font_size_px,
            f32::from_bits(SCALE.load(Ordering::Relaxed)),
            (&raw mut result).cast(),
            receive,
        );
    }
    result
}
