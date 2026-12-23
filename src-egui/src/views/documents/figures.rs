//! Inline artwork. Capture only embedded bytes and publish-time snapshots.
//! No URL or document-controlled file name reaches the decoder.
use super::html_preview::attr;
use crate::ui::blocks::loader::{self, Load, Res};
use egui::{Color32, Rect, Sense, Ui, Vec2, pos2, vec2};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

#[derive(Clone, PartialEq)]
pub struct Artwork {
    pub alt: String,
    source: Arc<str>,
    key: u64,
    svg: bool,
    width: Option<f32>,
    percent: Option<f32>,
    height: Option<f32>,
}

impl std::fmt::Debug for Artwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Artwork")
            .field("bytes", &self.source.len())
            .field("svg", &self.svg)
            .finish_non_exhaustive()
    }
}

fn positive(s: &str) -> Option<f32> {
    s.trim()
        .trim_end_matches("px")
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0. && *v <= 65536.)
}

/// Resolve once on the document worker. Bound total bytes even if a sidecar
/// entry is referenced by hundreds of tags in a small document.
pub struct Sources<'a> {
    images: Option<&'a serde_json::Value>,
    remaining: usize,
}

impl<'a> Sources<'a> {
    pub fn new(resources: Option<&'a serde_json::Value>) -> Self {
        Self {
            images: resources.and_then(|v| v.get("images")),
            remaining: 32 * 1024 * 1024,
        }
    }

    pub fn image(&mut self, attrs: &str, alt: &str, svg: Option<&str>) -> Option<Artwork> {
        let url;
        let (source, vector) = if let Some(raw) = svg {
            if raw.len() > 4 * 1024 * 1024 {
                return None;
            }
            (raw, true)
        } else {
            url = attr(attrs, "src")?;
            let src = url.trim();
            let data = if src.starts_with("data:") {
                src
            } else {
                self.images?.get(src)?.as_str()?
            };
            let (kind, _) = data.split_once(',')?;
            if kind.len() > 80 {
                return None;
            }
            let kind = kind.strip_prefix("data:image/")?.strip_suffix(";base64")?;
            let kind = kind.split(';').next()?;
            let vector = match kind {
                "png" | "jpeg" | "jpg" | "gif" | "webp" | "avif" | "bmp" | "apng" => false,
                "svg+xml" => true,
                _ => return None,
            };
            (data, vector)
        };
        self.remaining = self.remaining.checked_sub(source.len())?;
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        let width = attr(attrs, "width");
        Some(Artwork {
            alt: alt.to_owned(),
            source: source.into(),
            key: hasher.finish(),
            svg: vector,
            width: width.as_deref().and_then(positive),
            percent: width
                .as_deref()
                .and_then(|v| v.trim().strip_suffix('%'))
                .and_then(positive),
            height: attr(attrs, "height").as_deref().and_then(positive),
        })
    }
}

impl Artwork {
    fn size(&self, available: f32, original: [usize; 2]) -> Vec2 {
        let natural = vec2(original[0].max(1) as f32, original[1].max(1) as f32);
        let ratio = natural.x / natural.y;
        let w = self
            .percent
            .map(|pct| available * pct / 100.)
            .or(self.width)
            .or_else(|| self.height.map(|h| h * ratio))
            .unwrap_or(natural.x);
        let h = self.height.unwrap_or(w / ratio);
        let scale = (available.max(1.) / w).min(1.).min(4096. / h);
        vec2(w, h) * scale
    }

    /// A failed decode falls through to the reader's ordinary alt-text card.
    pub fn show(&self, ui: &mut Ui) -> bool {
        let id = egui::Id::unique(("document-artwork-size", self.key));
        let estimate = ui.data(|d| d.get_temp(id)).unwrap_or([160, 90]);
        let size = self.size(ui.available_width(), estimate);
        // Don't pin a document's entire image set in the texture cache.
        if !ui.is_rect_visible(Rect::from_min_size(ui.next_widget_position(), size)) {
            ui.allocate_exact_size(size, Sense::hover());
            return true;
        }
        let source = self.source.clone();
        let name = format!("docimg\0{}", self.key);
        let svg = self.svg;
        let state = loader::fetch(ui.ctx(), name.clone(), move |ctx| {
            if svg && !cfg!(claudette_image_bridge) {
                return Err("SVG preview is unavailable".into());
            }
            let decoded;
            let bytes = if source.starts_with("data:") {
                decoded = loader::data_url_bytes(&source).ok_or("Invalid image data")?;
                decoded.as_slice()
            } else {
                source.as_bytes()
            };
            if bytes.len() as u64 > loader::MAX_IMAGE_BYTES {
                return Err("Image is too large".into());
            }
            let path = if svg { "figure.svg" } else { "figure.png" };
            crate::ui::pictures::upload_limited(ctx, name, path, bytes, 1536).map(Res::Image)
        });
        let pic = match state {
            Load::Ready(Res::Image(pic)) => Some(pic),
            Load::Loading => None,
            _ => return false,
        };
        let original = pic.as_ref().map_or(estimate, |p| p.size);
        let size = self.size(ui.available_width(), original);
        let (r, response) = ui.allocate_exact_size(size, Sense::hover());
        if let Some(pic) = pic {
            if ui.is_rect_visible(r) {
                ui.data_mut(|d| d.insert_temp(id, original));
                ui.painter().image(
                    pic.texture.id(),
                    r,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
        } else {
            ui.painter().rect_filled(r, 3., ui.visuals().faint_bg_color);
        }
        response.on_hover_text(&self.alt);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_and_inline_images_scale_down_without_network_or_filesystem_access() {
        let resources = serde_json::json!({"images":{"graphic.png":"data:image/png;base64,eHl6"}});
        let mut src = Sources::new(Some(&resources));
        for name in [
            "https://example.invalid/a.png",
            "file:///tmp/private",
            "data:text/html;base64,eHl6",
            "../graphic.png",
        ] {
            assert!(src.image(&format!("src='{name}'"), "alt", None).is_none());
        }
        let pinned = src
            .image("src='graphic.png' width='200'", "A", None)
            .unwrap();
        let inline = src
            .image("src='data:image/png;base64,eHl6' width='50%'", "B", None)
            .unwrap();
        assert_eq!(inline.key, pinned.key);
        assert_eq!(pinned.size(128., [640, 320]), vec2(128., 64.));
        assert_eq!(pinned.size(730., [640, 320]), vec2(200., 100.));
        assert_eq!(inline.size(730., [640, 320]), vec2(365., 182.5));
        src.remaining = 3;
        assert!(src.image("src='graphic.png'", "B", None).is_none());
        assert!(!format!("{inline:?}").contains("eHl6"));
    }
}
