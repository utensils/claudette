//! Decoders shared by file tabs, rich blocks and inline images. Call from a
//! worker, never from the frame loop. Textures carry the source dimensions so
//! resizing a pane can reuse its thumbnail at any display scale.
use super::blocks::loader::Picture;
use egui::{ColorImage, Context, TextureOptions};

pub const MAX_SIDE: usize = 3072;

pub fn is_image(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, s)| {
        matches!(
            s.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" | "avif" | "apng"
        )
    })
}

struct Decoded {
    pixels: ColorImage,
    size: [usize; 2],
}

pub fn upload(ctx: &Context, name: String, path: &str, bytes: &[u8]) -> Result<Picture, String> {
    upload_limited(ctx, name, path, bytes, MAX_SIDE)
}

pub fn upload_limited(
    ctx: &Context,
    name: String,
    path: &str,
    bytes: &[u8],
    cap: usize,
) -> Result<Picture, String> {
    let max_side = ctx.input(|i| i.max_texture_side);
    let limit = if max_side == 0 {
        2048
    } else {
        max_side.min(MAX_SIDE)
    };
    let limit = limit.min(cap);
    let Decoded { pixels, size } = decode(path, bytes, limit)?;
    if pixels.width().max(pixels.height()) > limit {
        return Err(format!(
            "Image dimensions exceed the {limit}px texture limit"
        ));
    }
    Ok(Picture {
        texture: ctx.load_texture(name, pixels, TextureOptions::LINEAR),
        size,
    })
}

#[cfg(claudette_image_bridge)]
fn decode(path: &str, bytes: &[u8], limit: usize) -> Result<Decoded, String> {
    use std::ffi::c_void;
    type Receive = unsafe extern "C" fn(*mut c_void, *const u8, usize, usize, usize, usize);
    unsafe extern "C" {
        fn claudette_egui_image_preview(
            bytes: *const u8,
            count: usize,
            limit: usize,
            vector: u8,
            result: *mut c_void,
            receive: Receive,
        );
    }

    unsafe extern "C" fn receive(
        result: *mut c_void,
        rgba: *const u8,
        w: usize,
        h: usize,
        source_w: usize,
        source_h: usize,
    ) {
        if rgba.is_null() || w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return;
        }
        // SAFETY: ImagePreview.swift calls synchronously with 4*w bytes per
        // row in a live CGContext, and the unique result pointer passed below.
        let (bytes, slot) = unsafe {
            (
                std::slice::from_raw_parts(rgba, w * h * 4),
                &mut *result.cast::<Option<Decoded>>(),
            )
        };
        *slot = Some(Decoded {
            pixels: ColorImage::from_rgba_premultiplied([w, h], bytes),
            size: [source_w, source_h],
        });
    }

    let mut decoded: Option<Decoded> = None;
    let kind = match path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("svg") => 1,
        Some("pdf") => 2,
        _ => 0,
    };
    // SAFETY: the Swift function consumes the borrowed slice and returns
    // before either the slice or the callback's output slot is dropped.
    unsafe {
        claudette_egui_image_preview(
            bytes.as_ptr(),
            bytes.len(),
            limit,
            kind,
            (&raw mut decoded).cast(),
            receive,
        );
    }
    decoded.ok_or_else(|| format!("Could not decode {path}"))
}

#[cfg(all(target_os = "macos", not(claudette_image_bridge)))]
fn decode(_path: &str, bytes: &[u8], _limit: usize) -> Result<Decoded, String> {
    let pixels = super::blocks::loader::decode_png(bytes)?;
    Ok(Decoded {
        size: pixels.resolution(),
        pixels,
    })
}

#[cfg(not(target_os = "macos"))]
use portable as decode;

#[cfg(any(not(target_os = "macos"), test))]
fn portable(_path: &str, bytes: &[u8], limit: usize) -> Result<Decoded, String> {
    use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
    use std::io::Cursor;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(96 * 1024 * 1024);
    limits.max_image_height = Some(16384);
    limits.max_image_width = Some(16384);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > 24 * 1024 * 1024
        || decoder.total_bytes() > 96 * 1024 * 1024
    {
        return Err("Image is too large to decode".into());
    }
    let rotation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(rotation);
    let size = [img.width() as usize, img.height() as usize];
    let thumb = if size[0].max(size[1]) > limit {
        img.thumbnail(limit as u32, limit as u32)
    } else {
        img
    };
    let rgba = thumb.into_rgba8();
    let pixels =
        ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba);
    Ok(Decoded { pixels, size })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_extensions_as_the_file_viewer() {
        for ext in [
            "png", "JPG", "jpeg", "gif", "webp", "svg", "ico", "bmp", "avif", "APNG",
        ] {
            assert!(is_image(&format!("folder.name/logo.{ext}")));
        }
        assert!(!is_image("logo.png.md"));
        assert!(!is_image("foo/bar"));
    }

    #[test]
    fn orientation_and_premultiplied_alpha_survive_the_worker_decode() {
        let mut buf = vec![];
        let mut enc = png::Encoder::new(&mut buf, 1, 2);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&[255, 0, 0, 255, 0, 0, 255, 128])
            .unwrap();
        let pic = decode("r.png", &buf, 128).unwrap();
        assert_eq!(pic.size, [1, 2]);
        assert_eq!(pic.pixels[(0, 0)], egui::Color32::RED);
        assert_eq!(pic.pixels[(0, 1)].to_array(), [0, 0, 128, 128]);
        assert!(decode("bad.png", b"not an image", 128).is_err());
        let other = portable("r.png", &buf, 1).unwrap();
        assert_eq!(other.size, [1, 2]);
        assert_eq!(other.pixels.resolution(), [1, 1]);
        let exact = portable("r.png", &buf, 128).unwrap();
        assert_eq!(exact.pixels.pixels(), pic.pixels.pixels());
        assert!(portable("bad.png", b"not an image", 128).is_err());
    }

    #[cfg(claudette_image_bridge)]
    #[test]
    fn small_pdf_first_page_fills_the_preview() {
        use std::fmt::Write;
        let mut pdf = String::from("%PDF-1.4\n");
        let mut entries = String::new();
        let drawing = "1 0 0 rg 0 0 50 25 re f\n";
        for (i, obj) in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /MediaBox [0 0 50 25] /Resources <<>> /Parent 2 0 R /Contents 4 0 R >>",
            &format!(
                "<< /Length {} >>\nstream\n{drawing}endstream",
                drawing.len()
            ),
        ]
        .into_iter()
        .enumerate()
        {
            writeln!(entries, "{:010} 00000 n ", pdf.len()).unwrap();
            writeln!(pdf, "{} 0 obj\n{obj}\nendobj", i + 1).unwrap();
        }
        let start = pdf.len();
        writeln!(pdf,"xref\n0 5\n0000000000 65535 f \n{entries}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF").unwrap();
        let pic = decode("chart.pdf", pdf.as_bytes(), 200).unwrap();
        assert_eq!(pic.pixels.resolution(), [200, 100]);
        for point in [(2, 2), (197, 97)] {
            let pixel = pic.pixels[point];
            assert!(
                pixel.r() > 200 && pixel.g() < 100 && pixel.b() < 100,
                "{point:?} = {pixel:?}"
            );
        }
        assert!(decode("chart.png", pdf.as_bytes(), 200).is_err());
        assert!(decode("chart.pdf", b"broken", 200).is_err());
    }

    #[cfg(claudette_image_bridge)]
    #[test]
    fn appkit_rasterizes_a_vector_without_a_webview() {
        let bytes=br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="12"><rect width="16" height="12" fill="red"/></svg>"#;
        let pic = decode("example.svg", bytes, 128).unwrap();
        for element in [
            r#"<image href="https://example.invalid/asset.png"/>"#,
            r#"<use href="file:///tmp/other.svg"/>"#,
            r#"<path style="fill:url(https://example.invalid/p)"/>"#,
            "<script/>",
        ] {
            let unsafe_ref = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="12">{element}</svg>"#
            );
            assert!(decode("blocked.svg", unsafe_ref.as_bytes(), 128).is_err());
        }
        assert_eq!(pic.size, [16, 12]);
        assert_eq!(pic.pixels[(2, 2)], egui::Color32::RED);
    }
}
