//! Inert library previews. Only visible cards request a version. Cache
//! small excerpts, never a whole HTML document or a live script context.
use super::{
    html_preview::{Node, Preview},
    model,
};
use crate::backend::{Command, documents::DocsCmd};
use crate::state::AppState;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::primitives::radius;
use claudette::model::Document;
use egui::{Rect, Stroke, StrokeKind, Ui};
use std::collections::{HashMap, HashSet};

const IN_FLIGHT: usize = 3;
const SAMPLE_BYTES: usize = 16 * 1024;
const MAX_ROWS: usize = 18;
type Key = (String, u32);

#[derive(Default, Debug)]
pub struct Cache {
    loading: HashSet<Key>,
    pages: HashMap<Key, Page>,
}
#[derive(Debug, Clone, Default)]
pub struct Page(Vec<(u8, String)>);

impl Page {
    pub fn parse(html: &str) -> Self {
        let end = html.floor_char_boundary(SAMPLE_BYTES.min(html.len()));
        let preview = Preview::parse(&html[..end]);
        let mut lines = Vec::new();
        for (i, node) in preview.nodes.iter().enumerate() {
            if lines.len() == MAX_ROWS {
                break;
            }
            // The web preview is a 1280 x 800 viewport. Do not put
            // JSON data from script tags in the miniature.
            let size = match node {
                Node::Heading { level: 1, .. } => 32,
                Node::Heading { .. } => 24,
                Node::Block(_) | Node::Rule | Node::Image(_) | Node::Figure(_) => continue,
                _ => 16,
            };
            if let Some(s) = preview.quote(i) {
                lines.push((size, model::clip(&s, 190)));
            }
        }
        Self(lines)
    }
}
impl Cache {
    pub(crate) fn page(&self, key: &Key) -> Option<&Page> {
        self.pages.get(key)
    }
    pub(crate) fn request(&mut self, key: &Key) -> bool {
        self.loading.len() < IN_FLIGHT
            && !self.pages.contains_key(key)
            && self.loading.insert(key.clone())
    }
    pub fn loaded(&mut self, id: String, number: u32, page: Page) {
        let key = (id, number);
        if self.loading.remove(&key) {
            self.pages.insert(key, page);
        }
    }
    pub fn retain(&mut self, hits: &[claudette::model::DocumentSearchHit]) {
        self.pages.retain(|(id, version), _| {
            hits.iter()
                .any(|h| h.document.id == *id && h.document.current_version == *version)
        });
    }
}
pub fn paint(ui: &Ui, s: &mut AppState, t: &ThemeTokens, rect: Rect, doc: &Document) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let key = (doc.id.clone(), doc.current_version);
    if s.documents.thumbnails.request(&key) {
        s.send(Command::Documents(DocsCmd::Thumbnail {
            id: key.0.clone(),
            number: key.1,
        }));
    }
    let sketch = s.documents.thumbnails.page(&key);
    draw(ui, t, rect, Some((&doc.id, doc.current_version)), sketch);
}
/// The miniature in `rect`: the page itself where the system can draw it,
/// else a sketch of its text; blank paper until either is there.
pub(crate) fn draw(
    ui: &Ui,
    t: &ThemeTokens,
    rect: Rect,
    doc: Option<(&str, u32)>,
    page: Option<&Page>,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect(
        rect,
        radius(t.radii.sm),
        t.c.app_bg,
        Stroke::new(1., t.c.border_subtle),
        StrokeKind::Inside,
    );
    let look = crate::webview::Look {
        dark: t.dark,
        background: t.c.app_bg,
    };
    if let Some(picture) = doc.and_then(|doc| crate::webview::picture(doc, look)) {
        // As wide as the box and from the top; a taller box stays blank below.
        let inner = rect.shrink(1.);
        let shape = crate::webview::PICTURE;
        let whole = inner.width() * shape.y / shape.x;
        let shown = whole.min(inner.height());
        let at = Rect::from_min_size(inner.min, egui::vec2(inner.width(), shown));
        let uv = Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., shown / whole));
        let r = (t.radii.sm - 1.).max(0.);
        let mut corners: egui::CornerRadius = radius(r);
        if shown < inner.height() {
            (corners.sw, corners.se) = (0, 0);
        }
        let shape = egui::epaint::RectShape::filled(at, corners, egui::Color32::WHITE);
        p.add(shape.with_texture(picture.id(), uv));
        return;
    }
    let Some(page) = page else {
        return;
    };
    let scale = rect.width() / 1280.;
    let mut y = rect.top() + scale * 18.;
    let x = rect.left() + scale * 10.;
    for (size, line) in &page.0 {
        if y >= rect.bottom() - 3. {
            break;
        }
        let weight = if *size > 16 {
            Weight::SemiBold
        } else {
            Weight::Regular
        };
        let font = sans((*size as f32 * scale).max(2.), weight);
        let g = p.layout(
            line.clone(),
            font,
            t.c.text_primary,
            rect.width() - scale * 20.,
        );
        let h = g.size().y;
        p.galley(egui::pos2(x, y), g, t.c.text_primary);
        y += h + scale * 16.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excerpts_are_bounded_and_omit_executable_content() {
        let content = format!(
            "<h1>Heading</h1><script>secret()</script><p>🔎 {}</p>",
            "é".repeat(30000)
        );
        let page = Page::parse(&content);
        assert_eq!(page.0[0], (32, "Heading".into()));
        assert!(
            page.0
                .iter()
                .all(|(_, s)| s.chars().count() <= 190 && !s.contains("secret"))
        );
        assert_eq!(Page::parse(&"<p>body</p>".repeat(50)).0.len(), MAX_ROWS);
    }
    #[test]
    fn only_load_a_page_once_and_bound_concurrency() {
        let mut cache = Cache::default();
        let key = |v| ("id".to_string(), v);
        assert!(cache.request(&key(1)));
        assert!(!cache.request(&key(1)));
        assert!(cache.request(&key(2)));
        assert!(cache.request(&key(3)));
        assert!(!cache.request(&key(4)));
        cache.loaded("id".into(), 1, Page::default());
        assert!(!cache.request(&key(1)));
        assert!(cache.request(&key(4)));
        cache.retain(&[]);
        assert!(cache.pages.is_empty());
    }
}
