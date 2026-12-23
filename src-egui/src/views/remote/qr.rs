//! The pairing QR code: `qrcodegen` encodes, egui paints the modules.

use egui::{Color32, Painter, Rect, pos2, vec2};

/// Dark modules, row-major, `size × size`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matrix {
    pub size: usize,
    pub dark: Vec<bool>,
}

impl Matrix {
    /// Encode `text` (byte mode, medium error
    /// correction); `None` when it doesn't fit a QR code.
    pub fn encode(text: &str) -> Option<Self> {
        let qr = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
        let size = usize::try_from(qr.size()).ok()?;
        let mut dark = Vec::with_capacity(size * size);
        for y in 0..qr.size() {
            for x in 0..qr.size() {
                dark.push(qr.get_module(x, y));
            }
        }
        Some(Self { size, dark })
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.dark[y * self.size + x]
    }

    /// Paint into `rect` (square) with a 4-module quiet zone, light
    /// background, whole-pixel modules so the code stays crisp.
    pub fn paint(&self, painter: &Painter, rect: Rect, ppp: f32) {
        let modules = self.size + 8;
        let side = rect.width().min(rect.height());
        // Snap each module to whole physical pixels.
        let module = ((side * ppp / modules as f32).floor().max(1.0)) / ppp;
        let drawn = module * modules as f32;
        let origin = rect.center() - vec2(drawn, drawn) / 2.0;
        let origin = pos2(
            (origin.x * ppp).round() / ppp,
            (origin.y * ppp).round() / ppp,
        );
        painter.rect_filled(
            Rect::from_min_size(origin, vec2(drawn, drawn)),
            0.0,
            Color32::WHITE,
        );
        for y in 0..self.size {
            // Runs of dark modules in a row become one rectangle.
            let mut x = 0;
            while x < self.size {
                if !self.is_dark(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < self.size && self.is_dark(x, y) {
                    x += 1;
                }
                let min = origin + vec2((start + 4) as f32 * module, (y + 4) as f32 * module);
                painter.rect_filled(
                    Rect::from_min_size(min, vec2((x - start) as f32 * module, module)),
                    0.0,
                    Color32::BLACK,
                );
            }
        }
    }
}
