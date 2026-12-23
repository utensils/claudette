//! Notices frames that look like the one on screen, for macOS.
//!
//! Metal does not say what a drawable still holds, so a frame there is painted
//! whole or, when nothing changed, not at all.

use egui::TexturesDelta;
use egui::epaint::ClippedShape;

use super::frames::{Frames, Look};

/// After this many different frames in a row (a scroll, an animation)...
const DIFFERENT: u32 = 8;

/// ...this many are painted without looking.
const REST: u32 = 24;

#[derive(Default)]
pub struct Unchanged {
    frames: Frames,
    alike: u32,
    different: u32,
    rest: u32,
}

impl Unchanged {
    /// Whether the window can keep what it shows. `needed`: it cannot, also
    /// because an earlier frame did not get there.
    pub fn check(
        &mut self,
        look: Look,
        needed: bool,
        shapes: &[ClippedShape],
        textures: &TexturesDelta,
    ) -> bool {
        #[expect(clippy::iter_over_hash_type)]
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.frames.texture_changed(*id, delta.is_whole());
            }
        }
        let same = self.same(look, needed, shapes);
        #[expect(clippy::iter_over_hash_type)]
        for id in &textures.free {
            self.frames.texture_freed(*id);
        }
        same
    }

    fn same(&mut self, look: Look, needed: bool, shapes: &[ClippedShape]) -> bool {
        if let Some(rest) = self.rest.checked_sub(1) {
            self.rest = rest;
            return false;
        }
        self.frames.push(look, shapes.to_vec());
        let alike = self.frames.unchanged();
        self.frames.show(1);
        if !alike {
            self.alike = 0;
            self.different += 1;
            if self.different == DIFFERENT {
                self.different = 0;
                self.rest = REST;
                self.frames.forget();
            }
            return false;
        }
        self.different = 0;
        self.alike += 1;
        if needed {
            self.alike = 0;
        }
        // The first one still goes out, in case Metal took the frame before it
        // but never showed it.
        self.alike > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::{ColorImage, ImageDelta};
    use egui::epaint::{Mesh, Shape};
    use egui::{Color32, Rect, TextureId, TextureOptions, pos2, vec2};

    const LOOK: Look = Look {
        size: [100, 100],
        pixels_per_point: 2.0,
        clear_color: [0.0; 4],
    };

    fn frame(x: f32) -> Vec<ClippedShape> {
        let rect = Rect::from_min_size(pos2(x, 5.0), vec2(20.0, 20.0));
        let clip = Rect::from_min_size(pos2(0.0, 0.0), vec2(50.0, 50.0));
        let mut picture = Mesh::with_texture(TextureId::Managed(3));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        picture.add_rect_with_uv(rect, uv, Color32::WHITE);
        vec![
            ClippedShape::new(clip, Shape::rect_filled(rect, 0.0, Color32::RED)),
            ClippedShape::new(clip, Shape::mesh(picture)),
        ]
    }

    fn check(u: &mut Unchanged, look: Look, needed: bool, x: f32) -> bool {
        u.check(look, needed, &frame(x), &TexturesDelta::default())
    }

    #[test]
    fn a_frame_is_left_out_once_two_like_it_were_painted() {
        let mut u = Unchanged::default();
        let left: Vec<bool> = [1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0]
            .map(|x| check(&mut u, LOOK, false, x))
            .to_vec();
        assert_eq!(left, [false, false, true, true, false, false, true]);
    }

    #[test]
    fn a_window_that_needs_a_frame_gets_one() {
        let mut u = Unchanged::default();
        for _ in 0..4 {
            check(&mut u, LOOK, false, 1.0);
        }
        assert!(!check(&mut u, LOOK, true, 1.0));
        let wider = Look {
            size: [120, 100],
            ..LOOK
        };
        check(&mut u, LOOK, false, 1.0);
        assert!(check(&mut u, LOOK, false, 1.0));
        assert!(!check(&mut u, wider, false, 1.0));
        let mut changed = TexturesDelta::default();
        let image = ColorImage::filled([1, 1], Color32::RED);
        changed.push(
            TextureId::Managed(3),
            ImageDelta::full(image, TextureOptions::LINEAR),
        );
        check(&mut u, wider, false, 1.0);
        assert!(check(&mut u, wider, false, 1.0));
        assert!(!u.check(wider, false, &frame(1.0), &changed));
        changed.clear();
    }

    #[test]
    fn stillness_is_noticed_after_an_animation() {
        let mut u = Unchanged::default();
        for i in 0..200 {
            assert!(!check(&mut u, LOOK, false, i as f32 / 10.0));
        }
        let painted = (0..100)
            .take_while(|_| !check(&mut u, LOOK, false, 0.0))
            .count();
        assert!(painted <= REST as usize + 2, "{painted}");
    }
}
