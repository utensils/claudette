//! The Lucide icons a repository can pick, pre-flattened
//! into polylines by `assets/icons/generate.py` (ISC, see
//! `assets/icons/LICENSE`). About 90 bytes an icon.

use egui::epaint::{PathShape, PathStroke};
use egui::{Color32, Painter, Pos2, Rect, Stroke, pos2};

static DATA: &[u8] = include_bytes!("../../assets/icons/lucide.bin");

/// `(name, strokes)` in the picker's order.
pub fn icons() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    let mut rest = DATA;
    std::iter::from_fn(move || {
        let end = rest.iter().position(|b| *b == 0)?;
        let name = std::str::from_utf8(&rest[..end]).ok()?;
        let len = rest.get(end + 1..end + 3)?;
        let len = usize::from(u16::from_le_bytes([len[0], len[1]]));
        let body = rest.get(end + 3..end + 3 + len)?;
        rest = &rest[end + 3 + len..];
        Some((name, body))
    })
}

/// The icon called `name`, tolerating case and spaces as `RepoIcon` does.
pub fn find(name: &str) -> Option<(&'static str, &'static [u8])> {
    let name = name.trim();
    icons().find(|(n, _)| n.eq_ignore_ascii_case(name))
}

struct Line {
    closed: bool,
    filled: bool,
    points: Vec<Pos2>,
}

/// Strokes on Lucide's 24 grid.
fn lines(mut data: &[u8]) -> impl Iterator<Item = Line> + '_ {
    std::iter::from_fn(move || {
        let (&flags, rest) = data.split_first()?;
        let (&n, rest) = rest.split_first()?;
        let points = rest.get(..usize::from(n) * 2)?;
        data = &rest[points.len()..];
        let (points, _) = points.as_chunks::<2>();
        Some(Line {
            closed: flags & 1 != 0,
            filled: flags & 2 != 0,
            points: points
                .iter()
                .map(|p| pos2(f32::from(p[0]) / 10.0, f32::from(p[1]) / 10.0))
                .collect(),
        })
    })
}

/// Paint icon `data` into the square `rect` with Lucide's 2/24 stroke.
pub fn paint(painter: &Painter, rect: Rect, data: &[u8], color: Color32) {
    let scale = rect.width().min(rect.height()) / 24.0;
    let width = 2.0 * scale;
    let stroke = PathStroke::new(width, color);
    for line in lines(data) {
        let points: Vec<Pos2> = line
            .points
            .iter()
            .map(|p| rect.min + p.to_vec2() * scale)
            .collect();
        if let [dot] = points[..] {
            painter.circle_filled(dot, width / 2.0, color);
        } else if line.filled {
            painter.add(PathShape::convex_polygon(
                points,
                color,
                Stroke::new(width, color),
            ));
        } else if line.closed {
            painter.add(PathShape::closed_line(points, stroke.clone()));
        } else {
            painter.add(PathShape::line(points, stroke.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_decodes_inside_the_grid() {
        let mut seen = std::collections::HashSet::new();
        for (name, data) in icons() {
            assert!(seen.insert(name), "duplicate {name}");
            let mut used = 0;
            for line in lines(data) {
                used += 2 + line.points.len() * 2;
                assert!(!line.points.is_empty(), "{name}");
                for p in &line.points {
                    assert!((0.0..=24.0).contains(&p.x) && (0.0..=24.0).contains(&p.y));
                }
            }
            assert_eq!(used, data.len(), "{name} is truncated");
        }
        assert!(seen.len() > 400, "only {}", seen.len());
        assert!(DATA.len() < 45_000, "{} bytes", DATA.len());
    }

    #[test]
    fn lookup_ignores_case_and_spaces() {
        assert_eq!(find(" Rocket ").map(|i| i.0), Some("rocket"));
        assert!(find("folder-git-2").is_some());
        assert!(find("not-an-icon").is_none());
    }
}
