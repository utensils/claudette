//! Agent-written documents as written: styles, layout and scripts, in the
//! system's web view. macOS only, where WebKit is part
//! of the OS; elsewhere the readers keep their static preview.
//!
//! The page and its limits are the ones the Tauri app uses
//! (`claudette::documents::protocol`): a sandboxed frame with an opaque
//! origin inside a page of ours, a strict policy, no WebRTC and no pings.
//! Nothing is created, and WebKit is not loaded, until a document shows.
//!
//! A web view is a real view above the egui surface. While a menu, dialog or
//! tooltip reaches over it, a picture of the page is drawn in its place.

#[cfg(target_os = "macos")]
mod diagrams;
#[cfg(test)]
mod guard_tests;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod messages;
#[cfg(all(target_os = "macos", any(debug_assertions, feature = "debug-server")))]
pub(crate) mod probe;

use claudette::documents::protocol::Unavailable;
use claudette::documents::settings::mark_unavailable;
use claudette::model::DocumentsUnavailableReason;
use egui::{Context, Rect, Ui};

pub use messages::Note;

/// What the reader has to do for a document this frame.
pub enum Shown {
    /// The page is on screen (or on its way). What it said since last frame.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Live(Vec<Note>),
    /// No web view here: draw the static preview.
    Unsupported,
}

/// The web view could not be hardened: agents and the CLI stop publishing for
/// the rest of the process and are told why (`doc_protocol.rs`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn refuse_documents(reason: Unavailable) {
    tracing::warn!(target: "claudette::documents", reason = reason.reason(), "showing static previews only");
    if hardening_failed(reason) {
        mark_unavailable(DocumentsUnavailableReason::WebviewHardening);
    }
}

/// A platform without documents has already said so itself.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn hardening_failed(reason: Unavailable) -> bool {
    matches!(
        reason,
        Unavailable::WebRtcNotDisabled | Unavailable::PingNotBlocked
    )
}

/// Where the documents are read from. Call once at launch; opens nothing.
pub fn init(db_path: std::path::PathBuf) {
    #[cfg(target_os = "macos")]
    macos::init(db_path);
    #[cfg(not(target_os = "macos"))]
    let _ = db_path;
}

/// Show a document version in `rect`. `slot` tells apart the places that can
/// show one at the same time.
pub fn show(ui: &Ui, slot: egui::Id, rect: Rect, doc: (&str, u32), look: Look) -> Shown {
    #[cfg(target_os = "macos")]
    return macos::show(ui, slot, rect, doc, look);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (ui, slot, rect, doc, look);
        Shown::Unsupported
    }
}

/// A picture of a document laid out at [`PICTURE`], once it is drawn.
pub fn picture(doc: (&str, u32), look: Look) -> Option<egui::TextureHandle> {
    #[cfg(target_os = "macos")]
    return macos::picture(doc, look);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (doc, look);
        None
    }
}

/// A Mermaid diagram, drawn off screen.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Diagram {
    Drawing,
    Drawn(egui::TextureHandle, egui::Vec2),
    /// Why, when Mermaid said so.
    Failed(String),
    /// No web view or no Mermaid here: show the source.
    Unsupported,
}

pub fn diagram(ctx: &Context, source: &str, look: Look) -> Diagram {
    #[cfg(target_os = "macos")]
    return macos::diagram(ctx, source, look);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (ctx, source, look);
        Diagram::Unsupported
    }
}

/// `THUMBNAIL_VIRTUAL_WIDTH` × `THUMBNAIL_VIRTUAL_HEIGHT`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const PICTURE: egui::Vec2 = egui::vec2(1280., 800.);

/// Once per frame, after everything is drawn: place the views asked for,
/// drop the rest, and hand WebKit its answers.
pub fn pump(ctx: &Context, frame: &eframe::Frame) {
    #[cfg(target_os = "macos")]
    macos::pump(ctx, frame);
    #[cfg(not(target_os = "macos"))]
    let _ = (ctx, frame);
}

/// The theme around a document.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Look {
    pub dark: bool,
    pub background: egui::Color32,
}

/// Whether something is drawn over `rect`, above `layer`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn covered(ctx: &Context, layer: egui::LayerId, rect: Rect) -> bool {
    ctx.memory(|m| {
        let areas = m.areas();
        areas
            .visible_layer_ids()
            .into_iter()
            .filter(|l| l.order > layer.order)
            .any(|l| m.area_rect(l.id).is_some_and(|r| r.intersects(rect)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_over_the_document_covers_it() {
        let ctx = Context::default();
        let rect = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(100., 100.));
        let frame = |at: Option<egui::Pos2>| {
            let mut hit = false;
            for _ in 0..2 {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let under = ui.layer_id();
                    if let Some(at) = at {
                        egui::Area::new(egui::Id::unique("menu"))
                            .order(egui::Order::Foreground)
                            .fixed_pos(at)
                            .show(ui.ctx(), |ui| ui.allocate_space(egui::vec2(40., 40.)));
                    }
                    hit = covered(ui.ctx(), under, rect);
                });
                out.textures_delta.clear();
            }
            hit
        };
        assert!(!frame(None));
        assert!(!frame(Some(egui::pos2(300., 0.))));
        assert!(frame(Some(egui::pos2(80., 80.))));
    }

    // The mark itself lasts for the process and would reach the other tests.
    #[test]
    fn only_a_hardening_failure_switches_documents_off() {
        assert!(hardening_failed(Unavailable::PingNotBlocked));
        assert!(hardening_failed(Unavailable::WebRtcNotDisabled));
        assert!(!hardening_failed(Unavailable::NotInitialized));
        let src = include_str!("mod.rs");
        let body = &src[src.find("fn refuse_documents(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        assert!(body.contains("if hardening_failed(reason) {\n        mark_unavailable("));
    }
}
