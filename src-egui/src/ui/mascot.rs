//! The five canonical mascot poses from `assets/mascot/*.svg`, painted as
//! crisp pixel rects (the artwork is `<rect>`s inside `<g>`s with
//! `shape-rendering: crispEdges`), including each pose's step animation.
//!
//! The SVG files are embedded verbatim and parsed at first use; their
//! `<style>` class fills are honoured. Neutral parts that are literally
//! default-dark tokens in the artwork (`.lid` = `--divider`, `.base` =
//! `--text-faint`, `.lp` = `--accent-primary`, `.z` = `--text-dim`) follow
//! the active theme, so default-dark stays pixel-identical while other themes
//! re-tint the laptop and "z"s. Body and bow keep the brand colours.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use egui::{Color32, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

use crate::theme::ThemeTokens;
use crate::theme::css::parse_color;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pose {
    Idle,
    Working,
    Done,
    NeedsYou,
    Offline,
}

impl Pose {
    pub const ALL: [Pose; 5] = [
        Pose::Idle,
        Pose::Working,
        Pose::Done,
        Pose::NeedsYou,
        Pose::Offline,
    ];

    fn svg(self) -> &'static str {
        match self {
            Pose::Idle => include_str!("../../../assets/mascot/mascot-idle.svg"),
            Pose::Working => include_str!("../../../assets/mascot/mascot-working.svg"),
            Pose::Done => include_str!("../../../assets/mascot/mascot-done.svg"),
            Pose::NeedsYou => include_str!("../../../assets/mascot/mascot-needs-you.svg"),
            Pose::Offline => include_str!("../../../assets/mascot/mascot-offline.svg"),
        }
    }
}

/// Allowed widths; 32 is the floor ("below it the eyes merge").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "full design-system size set; Phase 1 paints 48 and 64"
)]
pub enum MascotSize {
    S32,
    S48,
    S64,
    S96,
}

impl MascotSize {
    pub fn width(self) -> f32 {
        match self {
            Self::S32 => 32.0,
            Self::S48 => 48.0,
            Self::S64 => 64.0,
            Self::S96 => 96.0,
        }
    }

    /// `Math.round(size * 820 / 1024)`.
    pub fn height(self) -> f32 {
        (self.width() * 820.0 / 1024.0).round()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Group {
        classes: Vec<String>,
        id: Option<String>,
        translate: Vec2,
        children: Vec<Node>,
    },
    Rect {
        classes: Vec<String>,
        rect: Rect,
        opacity: f32,
        delay: f32,
    },
}

#[derive(Debug, Clone)]
pub struct MascotArt {
    view_min: Vec2,
    view_size: Vec2,
    fills: HashMap<String, Color32>,
    root: Vec<Node>,
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!(" {name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
}

fn classes(tag: &str) -> Vec<String> {
    attr(tag, "class")
        .map(|c| c.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

fn parse_translate(t: &str) -> Vec2 {
    let Some(inner) = t
        .trim()
        .strip_prefix("translate(")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return Vec2::ZERO;
    };
    let nums: Vec<f32> = inner
        .split([' ', ','])
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    vec2(
        nums.first().copied().unwrap_or(0.0),
        nums.get(1).copied().unwrap_or(0.0),
    )
}

/// Top-level `.cls{fill:#hex}` rules from the `<style>` block.
fn parse_fills(style: &str) -> HashMap<String, Color32> {
    let mut out = HashMap::new();
    let mut rest = style;
    while let Some(dot) = rest.find('.') {
        let after = &rest[dot + 1..];
        let Some(open) = after.find('{') else { break };
        let Some(close) = after.find('}') else { break };
        let name = &after[..open];
        if close > open
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && let Some(fill) = after[open + 1..close].strip_prefix("fill:")
            && let Some(c) = parse_color(fill)
        {
            out.insert(name.to_string(), c.to_color32());
        }
        rest = &after[open.min(close)..];
    }
    out
}

impl MascotArt {
    pub fn parse(svg: &str) -> Result<Self, String> {
        let mut view_min = Vec2::ZERO;
        let mut view_size = vec2(1024.0, 820.0);
        let mut fills = HashMap::new();
        let mut stack: Vec<Node> = vec![Node::Group {
            classes: vec![],
            id: None,
            translate: Vec2::ZERO,
            children: vec![],
        }];
        let mut rest = svg;
        while let Some(open) = rest.find('<') {
            let close = rest[open..].find('>').ok_or("unterminated tag")? + open;
            let tag = &rest[open..=close];
            rest = &rest[close + 1..];
            if tag.starts_with("<svg") {
                if let Some(vb) = attr(tag, "viewBox") {
                    let n: Vec<f32> = vb
                        .split_whitespace()
                        .filter_map(|s| s.parse().ok())
                        .collect();
                    if n.len() == 4 {
                        view_min = vec2(n[0], n[1]);
                        view_size = vec2(n[2], n[3]);
                    }
                }
            } else if tag.starts_with("<style") {
                let end = rest.find("</style>").ok_or("unterminated style")?;
                fills = parse_fills(&rest[..end]);
                rest = &rest[end + "</style>".len()..];
            } else if tag.starts_with("<g") {
                stack.push(Node::Group {
                    classes: classes(tag),
                    id: attr(tag, "id").map(str::to_string),
                    translate: attr(tag, "transform")
                        .map(parse_translate)
                        .unwrap_or(Vec2::ZERO),
                    children: vec![],
                });
            } else if tag.starts_with("</g") {
                let node = stack.pop().ok_or("unbalanced </g>")?;
                match stack.last_mut() {
                    Some(Node::Group { children, .. }) => children.push(node),
                    _ => return Err("unbalanced </g>".into()),
                }
            } else if tag.starts_with("<rect") {
                let num = |n: &str| {
                    attr(tag, n)
                        .and_then(|v| v.parse::<f32>().ok())
                        .unwrap_or(0.0)
                };
                let delay = attr(tag, "style")
                    .and_then(|s| s.strip_prefix("animation-delay:"))
                    .and_then(|s| s.trim_end_matches(';').trim_end_matches('s').parse().ok())
                    .unwrap_or(0.0);
                let rect = Node::Rect {
                    classes: classes(tag),
                    rect: Rect::from_min_size(
                        pos2(num("x"), num("y")),
                        vec2(num("width"), num("height")),
                    ),
                    opacity: attr(tag, "opacity")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1.0),
                    delay,
                };
                match stack.last_mut() {
                    Some(Node::Group { children, .. }) => children.push(rect),
                    _ => return Err("rect outside group".into()),
                }
            }
        }
        if stack.len() != 1 {
            return Err("unclosed <g>".into());
        }
        let root = match stack.pop() {
            Some(Node::Group { children, .. }) => children,
            _ => vec![],
        };
        Ok(Self {
            view_min,
            view_size,
            fills,
            root,
        })
    }

    #[cfg(test)]
    pub fn rect_count(&self) -> usize {
        fn count(nodes: &[Node]) -> usize {
            nodes
                .iter()
                .map(|n| match n {
                    Node::Group { children, .. } => count(children),
                    Node::Rect { .. } => 1,
                })
                .sum()
        }
        count(&self.root)
    }
}

fn art(pose: Pose) -> &'static MascotArt {
    static ARTS: OnceLock<Vec<MascotArt>> = OnceLock::new();
    let arts = ARTS.get_or_init(|| {
        Pose::ALL
            .iter()
            .map(|p| {
                MascotArt::parse(p.svg()).unwrap_or(MascotArt {
                    view_min: Vec2::ZERO,
                    view_size: vec2(1024.0, 820.0),
                    fills: HashMap::new(),
                    root: vec![],
                })
            })
            .collect()
    });
    let idx = Pose::ALL.iter().position(|p| *p == pose).unwrap_or(0);
    &arts[idx]
}

/// Keyframe timing for a pose: (period s, delays s, boundary fractions).
fn timeline(pose: Pose) -> (f64, &'static [f64], &'static [f64]) {
    match pose {
        Pose::Idle => (4.2, &[0.0], &[0.0, 0.92, 0.96]),
        Pose::Working => (
            1.12,
            &[0.0, 0.14, 0.28, 0.42, 0.56, 0.70, 0.84, 0.98],
            &[0.0, 0.38],
        ),
        Pose::Done => (3.2, &[0.0], &[0.0, 0.70, 0.73, 0.76, 0.79, 0.82, 0.85]),
        Pose::NeedsYou => (1.12, &[0.0], &[0.0, 0.25, 0.5, 0.75]),
        Pose::Offline => (2.8, &[0.0, 0.45, 0.9], &[0.0, 0.12, 0.36, 0.60, 0.72]),
    }
}

/// Time until the pose's next keyframe step.
pub fn next_change(pose: Pose, t: f64) -> Duration {
    let (period, delays, bounds) = timeline(pose);
    let mut best = period;
    for d in delays {
        let local = (t - d).rem_euclid(period);
        for b in bounds {
            let mut wait = (b * period - local).rem_euclid(period);
            if wait < 1e-3 {
                wait += period;
            }
            best = best.min(wait);
        }
    }
    Duration::from_secs_f64(best.max(0.01))
}

fn phase(t: f64, delay: f64, period: f64) -> f64 {
    (t - delay).rem_euclid(period) / period
}

/// `steps(1)` keyframe lookup: the value of the last stop at or before `p`.
fn step_value(p: f64, stops: &[(f64, f32)]) -> f32 {
    stops
        .iter()
        .rev()
        .find(|(at, _)| p >= *at)
        .map(|(_, v)| *v)
        .unwrap_or(stops[0].1)
}

#[derive(Clone, Copy)]
struct Frame {
    t: f64,
    animate: bool,
    pose: Pose,
}

impl Frame {
    fn has(classes: &[String], c: &str) -> bool {
        classes.iter().any(|x| x == c)
    }

    /// (visible, opacity multiplier, extra translate) for an element.
    fn eval(
        &self,
        classes: &[String],
        id: Option<&str>,
        delay: f32,
        sibling_index: usize,
    ) -> (bool, f32, Vec2) {
        let mut visible = true;
        let mut opacity = 1.0f32;
        let mut ty = 0.0f32;
        let blink =
            self.animate && phase(self.t, 0.0, 4.2) >= 0.92 && phase(self.t, 0.0, 4.2) < 0.96;
        if Self::has(classes, "shut") {
            visible = blink;
        }
        if Self::has(classes, "open") {
            visible = !blink;
        }
        if Self::has(classes, "arm") {
            let p = phase(self.t, 0.0, 1.12);
            let b_up = self.animate && ((0.25..0.5).contains(&p) || p >= 0.75);
            if Self::has(classes, "a") {
                visible = !b_up;
            }
            if Self::has(classes, "b") {
                visible = b_up;
            }
        }
        if Self::has(classes, "px") {
            opacity = if self.animate {
                if phase(self.t, delay as f64, 1.12) < 0.38 {
                    1.0
                } else {
                    0.0
                }
            } else if sibling_index < 4 {
                // `.px:nth-child(-n+4)` (1-based) in the reduced-motion frame.
                1.0
            } else {
                0.0
            };
        }
        for (i, z) in ["z1", "z2", "z3"].iter().enumerate() {
            if Self::has(classes, z) {
                if self.animate {
                    let p = phase(self.t, i as f64 * 0.45, 2.8);
                    opacity = step_value(p, &[(0.0, 0.0), (0.12, 1.0), (0.72, 0.0)]);
                    ty = step_value(p, &[(0.0, 7.0), (0.12, 0.0), (0.36, -7.0), (0.60, -14.0)]);
                } else {
                    opacity = 1.0;
                }
            }
        }
        if self.pose == Pose::Done && self.animate {
            let p = phase(self.t, 0.0, 3.2);
            if Self::has(classes, "hop") {
                ty += step_value(
                    p,
                    &[
                        (0.0, 0.0),
                        (0.70, -32.0),
                        (0.73, -48.0),
                        (0.76, -32.0),
                        (0.79, 0.0),
                        (0.82, 6.0),
                        (0.85, 0.0),
                    ],
                );
            }
            if id == Some("bow") {
                ty += step_value(
                    p,
                    &[
                        (0.0, 0.0),
                        (0.70, 12.0),
                        (0.73, 4.0),
                        (0.76, -12.0),
                        (0.79, -28.0),
                        (0.82, -12.0),
                        (0.85, 0.0),
                    ],
                );
            }
        }
        (visible, opacity, vec2(0.0, ty))
    }
}

struct PaintCtx<'a> {
    painter: &'a egui::Painter,
    origin: egui::Pos2,
    scale: f32,
    view_min: Vec2,
    ppp: f32,
    fills: &'a HashMap<String, Color32>,
    overrides: &'a HashMap<&'static str, Color32>,
    frame: Frame,
}

impl PaintCtx<'_> {
    fn fill_for(&self, classes: &[String]) -> Option<Color32> {
        classes.iter().rev().find_map(|c| {
            self.overrides
                .get(c.as_str())
                .or_else(|| self.fills.get(c))
                .copied()
        })
    }

    fn snap(&self, v: f32) -> f32 {
        (v * self.ppp).round() / self.ppp
    }

    fn paint(&self, nodes: &[Node], offset: Vec2, inherited: Option<Color32>, opacity: f32) {
        for (idx, node) in nodes.iter().enumerate() {
            match node {
                Node::Group {
                    classes,
                    id,
                    translate,
                    children,
                } => {
                    let (visible, op, extra) = self.frame.eval(classes, id.as_deref(), 0.0, idx);
                    if !visible || op <= 0.0 {
                        continue;
                    }
                    let fill = self.fill_for(classes).or(inherited);
                    self.paint(children, offset + *translate + extra, fill, opacity * op);
                }
                Node::Rect {
                    classes,
                    rect,
                    opacity: own,
                    delay,
                } => {
                    let (visible, op, extra) = self.frame.eval(classes, None, *delay, idx);
                    let alpha = opacity * op * own;
                    if !visible || alpha <= 0.0 {
                        continue;
                    }
                    let color = self
                        .fill_for(classes)
                        .or(inherited)
                        .unwrap_or(Color32::BLACK);
                    let to_screen = |p: egui::Pos2| {
                        let v = (p.to_vec2() + offset + extra - self.view_min) * self.scale;
                        pos2(
                            self.snap(self.origin.x + v.x),
                            self.snap(self.origin.y + v.y),
                        )
                    };
                    let r = Rect::from_min_max(to_screen(rect.min), to_screen(rect.max));
                    if r.width() > 0.0 && r.height() > 0.0 {
                        self.painter
                            .rect_filled(r, 0.0, color.gamma_multiply(alpha));
                    }
                }
            }
        }
    }
}

fn theme_overrides(t: &ThemeTokens) -> HashMap<&'static str, Color32> {
    HashMap::from([
        ("lid", t.c.divider),
        ("base", t.c.text_faint),
        ("lp", t.c.accent_primary),
        ("z", t.c.text_dim),
    ])
}

/// How a pose animates. Idle must cost nothing, so only poses that report
/// live activity loop; a one-off celebration plays briefly then rests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Motion {
    /// Never schedules a repaint (the resting frame).
    Still,
    /// Loops for as long as the pose is shown.
    Loop,
    /// Plays for this many seconds after the pose first appears, then rests.
    For(f64),
}

/// The animation policy for a pose. `Idle` (the dashboard's default) and
/// `Offline` are static: their blink and "z" loops would wake the app about
/// once a second forever. `Working` and `NeedsYou` mean an agent is running
/// or waiting on the user, so they loop. `Done` hops for two cycles.
pub fn motion(pose: Pose) -> Motion {
    match pose {
        Pose::Working | Pose::NeedsYou => Motion::Loop,
        Pose::Done => Motion::For(timeline(Pose::Done).0 * 2.0),
        Pose::Idle | Pose::Offline => Motion::Still,
    }
}

/// Seconds of animation left, given when the pose appeared (`None` =
/// forever, `Some(0)` = rest now).
pub fn remaining(m: Motion, since: f64, now: f64) -> Option<f64> {
    match m {
        Motion::Still => Some(0.0),
        Motion::Loop => None,
        Motion::For(secs) => Some((since + secs - now).max(0.0)),
    }
}

/// Paint a pose filling `rect` (width-driven, 1024:820 aspect). `left`:
/// seconds of animation left (`None` = loop, `Some(0)` = still).
fn paint_for(ui: &Ui, rect: Rect, pose: Pose, t: &ThemeTokens, left: Option<f64>) {
    let still = crate::theme::motion::still(ui.ctx());
    let animate = !still && left.is_none_or(|l| l > 0.0);
    let a = art(pose);
    let time = ui.input(|i| i.time);
    let overrides = theme_overrides(t);
    let ctx = PaintCtx {
        painter: ui.painter(),
        origin: rect.min,
        scale: rect.width() / a.view_size.x,
        view_min: a.view_min,
        ppp: ui.ctx().pixels_per_point(),
        fills: &a.fills,
        overrides: &overrides,
        frame: Frame {
            t: time,
            animate,
            pose,
        },
    };
    ctx.paint(&a.root, Vec2::ZERO, None, 1.0);
    if animate {
        let mut next = next_change(pose, time);
        if let Some(l) = left {
            // Wake once more at the deadline to paint the resting frame.
            next = next.min(Duration::from_secs_f64(l.max(0.01)));
        }
        ui.ctx().request_repaint_after(next);
    }
}

/// Allocate and paint a mascot, animated per [`motion`].
pub fn mascot(ui: &mut Ui, pose: Pose, size: MascotSize, t: &ThemeTokens) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size.width(), size.height()), Sense::hover());
    let now = ui.input(|i| i.time);
    // When this mascot started showing `pose` (reset on every pose change).
    let key = resp.id.with("mascot-pose-since");
    let since = ui.data_mut(|d| {
        let slot = d.get_temp_mut_or_insert_with(key, || (pose, now));
        if slot.0 != pose {
            *slot = (pose, now);
        }
        slot.1
    });
    if ui.is_rect_visible(rect) {
        paint_for(ui, rect, pose, t, remaining(motion(pose), since, now));
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_poses_parse() {
        for pose in Pose::ALL {
            let a = MascotArt::parse(pose.svg()).unwrap_or_else(|e| panic!("{pose:?}: {e}"));
            assert_eq!(a.view_size, vec2(1024.0, 820.0));
            assert_eq!(a.view_min, vec2(0.0, 40.0));
            assert!(
                a.rect_count() >= 38,
                "{pose:?} has {} rects",
                a.rect_count()
            );
            assert_eq!(a.fills.get("o"), Some(&Color32::from_rgb(0xe3, 0x6f, 0x4c)));
            assert_eq!(
                a.fills.get("lid"),
                Some(&Color32::from_rgb(0x3d, 0x38, 0x32))
            );
        }
    }

    #[test]
    fn default_dark_overrides_match_the_artwork() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let o = theme_overrides(&t);
        let fills = &MascotArt::parse(Pose::Working.svg()).unwrap().fills;
        for (class, color) in o {
            assert_eq!(
                fills.get(class),
                Some(&color),
                ".{class} drifts from default-dark"
            );
        }
    }

    #[test]
    fn sizes_match_mascot_tsx() {
        assert_eq!(MascotSize::S32.height(), 26.0);
        assert_eq!(MascotSize::S64.height(), 51.0);
        assert_eq!(MascotSize::S96.height(), 77.0);
    }

    #[test]
    fn next_change_is_bounded() {
        for pose in Pose::ALL {
            let (period, _, _) = timeline(pose);
            for t in [0.0, 0.33, 1.7, 9.9] {
                let d = next_change(pose, t).as_secs_f64();
                assert!(d > 0.0 && d <= period + 1e-9, "{pose:?} at {t}: {d}");
            }
        }
    }

    #[test]
    fn only_active_poses_loop() {
        assert_eq!(motion(Pose::Idle), Motion::Still);
        assert_eq!(motion(Pose::Offline), Motion::Still);
        assert_eq!(motion(Pose::Working), Motion::Loop);
        assert_eq!(motion(Pose::NeedsYou), Motion::Loop);
        let Motion::For(secs) = motion(Pose::Done) else {
            panic!("Done should play a bounded celebration");
        };
        assert_eq!(remaining(Motion::For(secs), 10.0, 11.0 + secs), Some(0.0));
        assert!(remaining(Motion::For(secs), 10.0, 11.0).unwrap() > 0.0);
        assert_eq!(remaining(Motion::Still, 0.0, 0.0), Some(0.0));
        assert_eq!(remaining(Motion::Loop, 0.0, 99.0), None);
    }

    #[test]
    fn idle_blinks_late_in_the_cycle() {
        let f = |t| Frame {
            t,
            animate: true,
            pose: Pose::Idle,
        };
        let shut = vec!["shut".to_string()];
        assert!(!f(1.0).eval(&shut, None, 0.0, 0).0);
        assert!(f(4.2 * 0.93).eval(&shut, None, 0.0, 0).0);
    }
}
