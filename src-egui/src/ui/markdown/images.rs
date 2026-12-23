//! Images in markdown. Only `data:` URLs are drawn: remote ones are blocked
//! and nothing in a chat resolves a relative path, so anything else keeps
//! its alt text and is never fetched.

use base64::Engine;
use egui::{Rect, Sense, Ui, Vec2, pos2, vec2};
use std::hash::{Hash, Hasher};

use super::Image;
use crate::theme::ThemeTokens;
use crate::ui::blocks::loader::{self, Load, Res};

/// The image types allowed in a data URL.
const TYPES: [(&str, &str); 9] = [
    ("png", "png"),
    ("jpeg", "jpg"),
    ("jpg", "jpg"),
    ("gif", "gif"),
    ("webp", "webp"),
    ("svg+xml", "svg"),
    ("x-icon", "ico"),
    ("bmp", "bmp"),
    ("avif", "avif"),
];

/// The type's file suffix and the payload, when `url` is an image data URL.
fn parse(url: &str) -> Option<(&'static str, bool, &str)> {
    let (head, payload) = url.strip_prefix("data:image/")?.split_once(',')?;
    let mut params = head.split(';');
    let kind = params.next()?.to_ascii_lowercase();
    let kind = if kind == "apng" { "png".into() } else { kind };
    let suffix = TYPES.iter().find(|t| t.0 == kind)?.1;
    Some((suffix, params.any(|p| p == "base64"), payload))
}

/// Whether this can be drawn; `local` when workspace files can be too.
pub(super) fn drawable(image: &Image, local: bool) -> bool {
    parse(&image.url).is_some()
        || local
            && !image.url.is_empty()
            && !image.url.contains(':')
            && !image.url.starts_with("//")
}

/// `intrinsic` at the size its tag asks for, within the width there is.
pub fn fit(image: &Image, [w, h]: [usize; 2], room: f32) -> Vec2 {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let size = match (image.width, image.height) {
        (Some(x), Some(y)) => vec2(x, y),
        (Some(x), None) => vec2(x, x * h / w),
        (None, Some(y)) => vec2(y * w / h, y),
        (None, None) => vec2(w, h),
    };
    size * (room / size.x).min(1.0)
}

fn bytes(url: &str) -> Result<(&'static str, Vec<u8>), String> {
    let (suffix, base64, payload) = parse(url).ok_or("Not an image")?;
    let bytes = if base64 {
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .map_err(|e| e.to_string())?
    } else {
        percent_encoding::percent_decode_str(payload).collect()
    };
    Ok((suffix, bytes))
}

/// Returns false when the image is not in the text itself.
pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, image: &Image) -> bool {
    let (alt, url) = (&image.alt, &image.url);
    if parse(url).is_none() {
        return false;
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hash);
    let key = format!("data-image\0{}\0{}", url.len(), hash.finish());
    let (owned, name) = (url.clone(), key.clone());
    let load = loader::fetch(ui.ctx(), key, move |ctx| {
        let (suffix, data) = bytes(&owned)?;
        let path = format!("inline.{suffix}");
        crate::ui::pictures::upload(ctx, name, &path, &data).map(Res::Image)
    });
    match load {
        Load::Ready(Res::Image(pic)) => {
            let size = fit(image, pic.size, ui.available_width());
            let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
            let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
            ui.painter()
                .image(pic.texture.id(), rect, uv, egui::Color32::WHITE);
            if !alt.is_empty() {
                response.on_hover_text(alt);
            }
        }
        Load::Loading => {
            ui.spinner();
        }
        _ => {
            ui.colored_label(t.c.text_muted, alt);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_data_images_are_drawn() {
        let dot = "data:image/png;base64,aGk=";
        let image = |url: &str| Image {
            url: url.into(),
            ..Default::default()
        };
        assert!(drawable(&image(dot), false));
        for url in [
            "https://x/y.png",
            "//x/y.png",
            "file:///a.png",
            "data:text/html,x",
            "",
        ] {
            assert!(!drawable(&image(url), false), "{url}");
            assert!(!drawable(&image(url), true), "{url}");
        }
        assert!(!drawable(&image("a.png"), false));
        assert!(drawable(&image("a.png"), true));
        assert_eq!(bytes(dot).unwrap(), ("png", b"hi".to_vec()));
        let svg = bytes("data:image/svg+xml;charset=utf-8,%3Csvg%2F%3E").unwrap();
        assert_eq!(svg, ("svg", b"<svg/>".to_vec()));
    }

    #[test]
    fn a_picture_keeps_its_shape_and_fits() {
        let mut image = Image::default();
        assert_eq!(fit(&image, [200, 100], 100.0), vec2(100.0, 50.0));
        assert_eq!(fit(&image, [20, 10], 100.0), vec2(20.0, 10.0));
        image.width = Some(50.0);
        assert_eq!(fit(&image, [200, 100], 100.0), vec2(50.0, 25.0));
        image.height = Some(80.0);
        assert_eq!(fit(&image, [0, 0], 25.0), vec2(25.0, 40.0));
    }
}
