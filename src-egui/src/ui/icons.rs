//! The 16-grid chrome glyphs from `assets/ui/glyphs.json`, parsed
//! at first use and painted as vector strokes (crisp at any DPI).
//!
//! Geometry: `viewBox 0 0 16 16`, `stroke-width 1.5`,
//! `stroke-linecap square`, `stroke-linejoin miter`; `<rect class="f">` and
//! `class="f"` paths are filled instead of stroked.

use std::collections::HashMap;
use std::sync::OnceLock;

use egui::epaint::{PathShape, PathStroke};
use egui::{Color32, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

/// Single source of truth for those glyphs.
pub const GLYPHS_JSON: &str = include_str!("../../../assets/ui/glyphs.json");

#[derive(Debug, Clone, PartialEq)]
pub struct SubPath {
    pub points: Vec<Pos2>,
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Path { subpaths: Vec<SubPath>, fill: bool },
    Rect { rect: Rect, fill: bool },
}

pub type Glyph = Vec<Node>;

fn registry() -> &'static HashMap<String, Glyph> {
    static REG: OnceLock<HashMap<String, Glyph>> = OnceLock::new();
    REG.get_or_init(|| parse_registry(GLYPHS_JSON).unwrap_or_default())
}

/// Parse the whole `glyphs.json` document.
pub fn parse_registry(json: &str) -> Result<HashMap<String, Glyph>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let obj = value.as_object().ok_or("glyphs.json is not an object")?;
    let mut out = HashMap::with_capacity(obj.len());
    for (name, entry) in obj {
        let svg = entry
            .get("svg")
            .and_then(|s| s.as_str())
            .ok_or_else(|| format!("{name}: missing svg"))?;
        out.insert(
            name.clone(),
            parse_svg(svg).map_err(|e| format!("{name}: {e}"))?,
        );
    }
    Ok(out)
}

/// The `›` and `⌄` characters drawn in lists and folded tool calls.
pub fn text_chevron(p: &egui::Painter, rect: Rect, collapsed: bool, color: Color32) {
    let c = rect.center();
    let at = |x: f32, y: f32| egui::pos2(c.x + x, c.y + y);
    let points = if collapsed {
        vec![at(-1., -2.5), at(1.5, 0.), at(-1., 2.5)]
    } else {
        vec![at(-2.5, 1.), at(0., 3.5), at(2.5, 1.)]
    };
    let stroke = egui::Stroke::new(1., color);
    p.add(egui::Shape::line(points, stroke));
}

#[cfg(test)]
pub fn exists(name: &str) -> bool {
    registry().contains_key(name)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!(" {name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
}

/// Parse the glyph SVG subset: `<path d>` and `<rect x y width height>`,
/// optionally `class="f"`.
pub fn parse_svg(svg: &str) -> Result<Glyph, String> {
    let mut nodes = Vec::new();
    let mut rest = svg;
    while let Some(open) = rest.find('<') {
        let close = rest[open..].find('>').ok_or("unterminated tag")? + open;
        let tag = &rest[open..=close];
        rest = &rest[close + 1..];
        let fill = attr(tag, "class").is_some_and(|c| c.split_whitespace().any(|c| c == "f"));
        if tag.starts_with("<path") {
            let d = attr(tag, "d").ok_or("path without d")?;
            nodes.push(Node::Path {
                subpaths: parse_path(d)?,
                fill,
            });
        } else if tag.starts_with("<rect") {
            let num = |n: &str| -> Result<f32, String> {
                attr(tag, n)
                    .ok_or_else(|| format!("rect without {n}"))?
                    .parse::<f32>()
                    .map_err(|e| e.to_string())
            };
            let (x, y, w, h) = (num("x")?, num("y")?, num("width")?, num("height")?);
            nodes.push(Node::Rect {
                rect: Rect::from_min_size(pos2(x, y), vec2(w, h)),
                fill,
            });
        } else if !tag.starts_with("</") {
            return Err(format!("unsupported element {tag}"));
        }
    }
    Ok(nodes)
}

fn tokenize(d: &str) -> Result<Vec<PathToken>, String> {
    let mut out = Vec::new();
    let chars: Vec<char> = d.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || c == ',' {
            i += 1;
        } else if c.is_ascii_alphabetic() {
            out.push(PathToken::Cmd(c));
            i += 1;
        } else if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            let start = i;
            i += 1;
            let mut seen_dot = c == '.';
            while i < chars.len() {
                let ch = chars[i];
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            let s: String = chars[start..i].iter().collect();
            out.push(PathToken::Num(
                s.parse().map_err(|_| format!("bad number {s:?}"))?,
            ));
        } else {
            return Err(format!("unexpected {c:?} in path"));
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PathToken {
    Cmd(char),
    Num(f32),
}

/// Parse `M/m/L/l/H/h/V/v/Z/z` path data (with implicit command repetition).
pub fn parse_path(d: &str) -> Result<Vec<SubPath>, String> {
    let tokens = tokenize(d)?;
    let mut subpaths: Vec<SubPath> = Vec::new();
    let mut current: Vec<Pos2> = Vec::new();
    let mut pos = pos2(0.0, 0.0);
    let mut start = pos;
    let mut cmd: Option<char> = None;
    let mut i = 0;

    let flush = |current: &mut Vec<Pos2>, subpaths: &mut Vec<SubPath>, closed: bool| {
        if current.len() >= 2 {
            subpaths.push(SubPath {
                points: std::mem::take(current),
                closed,
            });
        } else {
            current.clear();
        }
    };

    while i < tokens.len() {
        if let PathToken::Cmd(c) = tokens[i] {
            i += 1;
            if c == 'Z' || c == 'z' {
                flush(&mut current, &mut subpaths, true);
                pos = start;
                cmd = None;
                continue;
            }
            cmd = Some(c);
        }
        let c = cmd.ok_or("number before any command")?;
        let mut num = || -> Result<f32, String> {
            match tokens.get(i) {
                Some(PathToken::Num(n)) => {
                    i += 1;
                    Ok(*n)
                }
                _ => Err(format!("missing argument for {c}")),
            }
        };
        match c {
            'M' | 'm' => {
                let (x, y) = (num()?, num()?);
                flush(&mut current, &mut subpaths, false);
                pos = if c == 'M' {
                    pos2(x, y)
                } else {
                    pos + vec2(x, y)
                };
                start = pos;
                current.push(pos);
                // Subsequent pairs are implicit linetos.
                cmd = Some(if c == 'M' { 'L' } else { 'l' });
            }
            'L' => {
                pos = pos2(num()?, num()?);
                current.push(pos);
            }
            'l' => {
                let (dx, dy) = (num()?, num()?);
                pos += vec2(dx, dy);
                current.push(pos);
            }
            'H' => {
                pos.x = num()?;
                current.push(pos);
            }
            'h' => {
                pos.x += num()?;
                current.push(pos);
            }
            'V' => {
                pos.y = num()?;
                current.push(pos);
            }
            'v' => {
                pos.y += num()?;
                current.push(pos);
            }
            other => return Err(format!("unsupported path command {other}")),
        }
    }
    flush(&mut current, &mut subpaths, false);
    Ok(subpaths)
}

/// Extend an open polyline's ends by `half` along their direction, which is
/// what `stroke-linecap: square` draws.
fn square_caps(points: &[Pos2], half: f32) -> Vec<Pos2> {
    let mut pts = points.to_vec();
    let n = pts.len();
    if n >= 2 {
        let d0 = (pts[0] - pts[1]).normalized();
        if d0.is_finite() {
            pts[0] += d0 * half;
        }
        let d1 = (pts[n - 1] - pts[n - 2]).normalized();
        if d1.is_finite() {
            pts[n - 1] += d1 * half;
        }
    }
    pts
}

#[cfg(test)]
pub fn has(name: &str) -> bool {
    registry().contains_key(name)
}

/// Paint a glyph into `rect` (a `size × size` box) in `color`.
pub fn paint(painter: &egui::Painter, rect: Rect, name: &str, color: Color32) {
    paint_turned(painter, rect, name, color, 0.);
}

/// `paint`, turned clockwise by `angle` radians about its centre.
pub fn paint_turned(painter: &egui::Painter, rect: Rect, name: &str, color: Color32, angle: f32) {
    let Some(glyph) = registry().get(name) else {
        debug_assert!(false, "unknown glyph {name}");
        return;
    };
    let scale = rect.width().min(rect.height()) / 16.0;
    let origin = rect.min;
    let turn = egui::emath::Rot2::from_angle(angle);
    let map = |p: Pos2| {
        let at = p.to_vec2() * scale;
        if angle == 0. {
            return origin + at;
        }
        let middle = egui::Vec2::splat(8. * scale);
        origin + middle + turn * (at - middle)
    };
    let width = 1.5 * scale;
    let stroke = Stroke::new(width, color);
    for node in glyph {
        match node {
            Node::Rect { rect: r, fill } if angle != 0. => {
                let corners = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                ];
                let pts = corners.map(map).to_vec();
                painter.add(if *fill {
                    PathShape::convex_polygon(pts, color, Stroke::NONE)
                } else {
                    PathShape::closed_line(pts, PathStroke::new(width, color))
                });
            }
            Node::Rect {
                rect: r,
                fill: true,
            } => {
                painter.rect_filled(Rect::from_min_max(map(r.min), map(r.max)), 0.0, color);
            }
            Node::Rect {
                rect: r,
                fill: false,
            } => {
                painter.rect_stroke(
                    Rect::from_min_max(map(r.min), map(r.max)),
                    0.0,
                    stroke,
                    StrokeKind::Middle,
                );
            }
            Node::Path { subpaths, fill } => {
                for sp in subpaths {
                    let pts: Vec<Pos2> = sp.points.iter().copied().map(map).collect();
                    if *fill {
                        painter.add(PathShape::convex_polygon(pts, color, Stroke::NONE));
                    } else if sp.closed {
                        painter.add(PathShape::closed_line(pts, PathStroke::new(width, color)));
                    } else {
                        let pts = square_caps(&pts, width / 2.0);
                        painter.add(PathShape::line(pts, PathStroke::new(width, color)));
                    }
                }
            }
        }
    }
}

/// `paint`, plus a translucent fill inside the glyph's outlined `<rect>`s:
/// for the pressed look of a panel toggle.
pub fn paint_rect_fill(
    painter: &egui::Painter,
    rect: Rect,
    name: &str,
    color: Color32,
    fill: Color32,
) {
    if let Some(glyph) = registry().get(name) {
        let scale = rect.width().min(rect.height()) / 16.0;
        let map = |p: Pos2| rect.min + p.to_vec2() * scale;
        for node in glyph {
            if let Node::Rect {
                rect: r,
                fill: false,
            } = node
            {
                painter.rect_filled(Rect::from_min_max(map(r.min), map(r.max)), 0.0, fill);
            }
        }
    }
    paint(painter, rect, name, color);
}

/// Allocate a non-interactive icon of `size` and paint it.
pub fn icon(ui: &mut Ui, name: &str, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint(ui.painter(), rect, name, color);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_parses() {
        let reg = parse_registry(GLYPHS_JSON).expect("glyphs.json parses");
        assert!(reg.len() >= 128, "only {} glyphs", reg.len());
        for (name, glyph) in &reg {
            assert!(!glyph.is_empty(), "{name} is empty");
            for node in glyph {
                if let Node::Path { subpaths, .. } = node {
                    assert!(!subpaths.is_empty(), "{name} has an empty path");
                    for sp in subpaths {
                        for p in &sp.points {
                            assert!(
                                (-0.01..=16.01).contains(&p.x) && (-0.01..=16.01).contains(&p.y),
                                "{name}: point {p:?} outside the 16-grid"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn chevron_uses_implicit_relative_lineto() {
        let sp = parse_path("M4 6l4 4 4-4").unwrap();
        assert_eq!(sp.len(), 1);
        assert_eq!(
            sp[0].points,
            vec![pos2(4.0, 6.0), pos2(8.0, 10.0), pos2(12.0, 6.0)]
        );
        assert!(!sp[0].closed);
    }

    #[test]
    fn separate_subpaths_and_close() {
        let sp = parse_path("M2 3h12l-4.5 4.5V13l-3 1V7.5Z M1 1h2").unwrap();
        assert_eq!(sp.len(), 2);
        assert!(sp[0].closed);
        assert_eq!(sp[0].points[1], pos2(14.0, 3.0));
        assert_eq!(sp[0].points[3], pos2(9.5, 13.0));
        assert!(!sp[1].closed);
    }

    #[test]
    fn rect_fill_class() {
        let g = parse_svg(r#"<rect class="f" x="2.5" y="7" width="2" height="2"/><rect x="5" y="5" width="9" height="9"/>"#).unwrap();
        assert!(matches!(g[0], Node::Rect { fill: true, .. }));
        assert!(matches!(g[1], Node::Rect { fill: false, .. }));
    }

    #[test]
    fn square_caps_extend_ends() {
        let pts = square_caps(&[pos2(0.0, 0.0), pos2(10.0, 0.0)], 0.75);
        assert_eq!(pts, vec![pos2(-0.75, 0.0), pos2(10.75, 0.0)]);
    }

    #[test]
    fn glyphs_used_by_the_shell_exist() {
        for name in [
            "sidebar",
            "dashboard",
            "settings",
            "filter",
            "add",
            "close",
            "chevron-down",
            "chevron-right",
            "branch",
            "folder",
            "folder-open",
            "file",
            "file-code",
            "file-diff",
            "refresh",
            "copy",
            "send",
            "stop",
            "thinking",
            "terminal",
            "search",
            "repository",
            "archive",
            "undo",
            "theme",
            "open-external",
            "check",
            "sub-agent",
            "model",
            "web",
            "edit",
            "chat-new",
            "chat",
            "clock",
            "timer",
        ] {
            assert!(exists(name), "missing glyph {name}");
        }
    }
}
