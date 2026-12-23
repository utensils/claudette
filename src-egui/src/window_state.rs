//! The main window's geometry in `app_settings["window:main"]`, in exactly
//! the JSON shape earlier releases wrote
//! (`SavedWindowState`): physical `x`/`y`/`width`/`height`, `maximized`,
//! and the logical bounds, scale factor and monitor rect beside them. An
//! upgraded install restores what it had saved.
//!
//! - **Restore** (`main.rs`, before the window exists): parse, drop sizes
//!   under 600×400, prefer the logical bounds, then pull the window onto a
//!   connected screen ([`restore`]). On macOS the screens come from
//!   `NSScreen`; elsewhere the saved monitor rect stands in, so a window is
//!   at least kept on the monitor it was last on.
//! - **Save** (`app.rs`, [`Tracker`]): after the window settles, a moved or
//!   resized window is written 250 ms after it stops changing, plus once
//!   on exit. Maximized or fullscreen keeps the last normal bounds
//!   (`build_next_state`); a minimized window is not recorded.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const KEY: &str = "window:main";
const MIN_WIDTH: u32 = 600;
const MIN_HEIGHT: u32 = 400;
const DEFAULT_WIDTH: f64 = 1200.0;
const DEFAULT_HEIGHT: f64 = 800.0;
/// Quiet time after the last move / resize before it is written.
pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
/// Changes during launch are the restore itself, not the user.
pub const SETTLE: Duration = Duration::from_millis(1500);

/// `SavedWindowState`, field for field.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedWindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_factor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_height: Option<u32>,
}

/// A screen in logical points (top-left origin, y down, as winit uses).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

impl Screen {
    fn intersects(&self, r: &Bounds) -> bool {
        r.x < self.x + self.width
            && r.x + r.width > self.x
            && r.y < self.y + self.height
            && r.y + r.height > self.y
    }

    fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// Outer position and inner size in logical points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What `main.rs` applies to the viewport builder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Restore {
    pub bounds: Bounds,
    pub maximized: bool,
}

fn positive(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && *v > 0.0)
}

/// `parse_saved_state`: corrupt JSON or a window under 600×400 is ignored.
pub fn parse(raw: &str) -> Option<SavedWindowState> {
    serde_json::from_str::<SavedWindowState>(raw)
        .ok()
        .filter(|s| s.width >= MIN_WIDTH && s.height >= MIN_HEIGHT)
}

/// The saved bounds in logical points: the logical fields when present,
/// else the physical ones over the saved scale factor (1 when unknown).
pub fn logical_bounds(s: &SavedWindowState) -> Bounds {
    let scale = positive(s.scale_factor).unwrap_or(1.0);
    Bounds {
        x: s.logical_x
            .filter(|v| v.is_finite())
            .unwrap_or(f64::from(s.x) / scale),
        y: s.logical_y
            .filter(|v| v.is_finite())
            .unwrap_or(f64::from(s.y) / scale),
        width: positive(s.logical_width).unwrap_or(f64::from(s.width) / scale),
        height: positive(s.logical_height).unwrap_or(f64::from(s.height) / scale),
    }
}

/// The saved monitor rect, in logical points.
fn saved_screen(s: &SavedWindowState) -> Option<Screen> {
    let scale = positive(s.scale_factor).unwrap_or(1.0);
    Some(Screen {
        x: f64::from(s.monitor_x?) / scale,
        y: f64::from(s.monitor_y?) / scale,
        width: f64::from(s.monitor_width?) / scale,
        height: f64::from(s.monitor_height?) / scale,
        scale,
    })
}

fn clamp_axis(pos: f64, size: f64, start: f64, extent: f64) -> f64 {
    if size >= extent {
        start
    } else {
        pos.clamp(start, start + extent - size)
    }
}

/// `restoreable_state_for_monitors` in logical space: the saved monitor
/// (same size, nearest), else a screen the window overlaps, else the
/// nearest; shrink only if the window is larger than it, then keep it
/// fully on that screen. With no screens known the saved monitor rect is
/// used; with neither, the bounds stand.
pub fn restore(saved: &SavedWindowState, screens: &[Screen]) -> Restore {
    let mut b = logical_bounds(saved);
    let fallback;
    let screens = if screens.is_empty() {
        fallback = saved_screen(saved);
        fallback.as_slice()
    } else {
        screens
    };
    if let Some(target) = pick_screen(saved, &b, screens) {
        b.width = b.width.min(target.width);
        b.height = b.height.min(target.height);
        b.x = clamp_axis(b.x, b.width, target.x, target.width);
        b.y = clamp_axis(b.y, b.height, target.y, target.height);
    }
    Restore {
        bounds: b,
        maximized: saved.maximized,
    }
}

fn dist2(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)
}

fn pick_screen(saved: &SavedWindowState, b: &Bounds, screens: &[Screen]) -> Option<Screen> {
    let mon = saved_screen(saved);
    let by_center = |c: (f64, f64)| {
        screens
            .iter()
            .copied()
            .min_by(|x, y| dist2(x.center(), c).total_cmp(&dist2(y.center(), c)))
    };
    mon.and_then(|m| {
        let same: Vec<Screen> = screens
            .iter()
            .copied()
            .filter(|s| (s.width - m.width).abs() < 1.0 && (s.height - m.height).abs() < 1.0)
            .collect();
        same.into_iter()
            .min_by(|x, y| dist2(x.center(), m.center()).total_cmp(&dist2(y.center(), m.center())))
    })
    .or_else(|| screens.iter().copied().find(|s| s.intersects(b)))
    .or_else(|| by_center(mon.map_or((b.x + b.width / 2.0, b.y + b.height / 2.0), |m| m.center())))
}

/// The window as egui reports it, converted to logical points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observed {
    pub bounds: Bounds,
    /// Native pixels per point (the OS scale factor).
    pub scale: f64,
    pub maximized: bool,
    pub fullscreen: bool,
    pub minimized: bool,
    /// The screen the window is on, when known (macOS). Looked up only
    /// when a state is written, not every frame.
    pub screen: Option<Screen>,
}

/// `read_current_state`: physical and logical bounds plus the monitor.
fn current(o: &Observed) -> SavedWindowState {
    let px = |v: f64| (v * o.scale).round();
    SavedWindowState {
        x: px(o.bounds.x) as i32,
        y: px(o.bounds.y) as i32,
        width: px(o.bounds.width).max(0.0) as u32,
        height: px(o.bounds.height).max(0.0) as u32,
        maximized: false,
        logical_x: Some(o.bounds.x),
        logical_y: Some(o.bounds.y),
        logical_width: Some(o.bounds.width),
        logical_height: Some(o.bounds.height),
        scale_factor: Some(o.scale),
        monitor_x: o.screen.map(|m| px(m.x) as i32),
        monitor_y: o.screen.map(|m| px(m.y) as i32),
        monitor_width: o.screen.map(|m| px(m.width) as u32),
        monitor_height: o.screen.map(|m| px(m.height) as u32),
    }
}

/// `build_next_state`: maximized / fullscreen keep the previous normal
/// bounds (or the 1200×800 default the first time).
pub fn build_next(existing: Option<SavedWindowState>, o: &Observed) -> SavedWindowState {
    let cur = current(o);
    if o.maximized || o.fullscreen {
        let mut base = existing.unwrap_or_else(|| {
            let (x, y) = o.screen.map_or((o.bounds.x, o.bounds.y), |s| {
                let (cx, cy) = s.center();
                (cx - DEFAULT_WIDTH / 2.0, cy - DEFAULT_HEIGHT / 2.0)
            });
            current(&Observed {
                bounds: Bounds {
                    x,
                    y,
                    width: DEFAULT_WIDTH,
                    height: DEFAULT_HEIGHT,
                },
                ..*o
            })
        });
        base.maximized = o.maximized && !o.fullscreen;
        return base;
    }
    cur
}

/// Read the window from egui's viewport info (points include egui's zoom
/// factor, which the UI font size drives; undo it to get OS points).
pub fn observe(ctx: &egui::Context) -> Option<Observed> {
    let zoom = f64::from(ctx.zoom_factor());
    ctx.input(|i| {
        let v = i.viewport();
        let outer = v.outer_rect?;
        let inner = v.inner_rect?;
        let scale = f64::from(v.native_pixels_per_point?);
        let bounds = Bounds {
            x: f64::from(outer.min.x) * zoom,
            y: f64::from(outer.min.y) * zoom,
            width: f64::from(inner.width()) * zoom,
            height: f64::from(inner.height()) * zoom,
        };
        Some(Observed {
            screen: None,
            bounds,
            scale,
            maximized: v.maximized.unwrap_or(false),
            fullscreen: v.fullscreen.unwrap_or(false),
            minimized: v.minimized.unwrap_or(false),
        })
    })
}

fn screen_for(b: &Bounds) -> Option<Screen> {
    let c = (b.x + b.width / 2.0, b.y + b.height / 2.0);
    screens()
        .into_iter()
        .find(|s| c.0 >= s.x && c.0 < s.x + s.width && c.1 >= s.y && c.1 < s.y + s.height)
}

/// Connected screens in logical points. macOS only (`NSScreen`); empty
/// elsewhere, where winit's monitors are not reachable before the window.
#[cfg(target_os = "macos")]
pub fn screens() -> Vec<Screen> {
    use objc2_app_kit::NSScreen;
    let Some(mtm) = objc2_foundation::MainThreadMarker::new() else {
        return Vec::new();
    };
    let all = NSScreen::screens(mtm);
    let mut out = Vec::new();
    // AppKit's origin is the primary screen's bottom-left; flip to top-left.
    let primary_h = all.firstObject().map(|s| s.frame().size.height);
    let Some(primary_h) = primary_h else {
        return out;
    };
    for s in all.iter() {
        let f = s.frame();
        out.push(Screen {
            x: f.origin.x,
            y: primary_h - (f.origin.y + f.size.height),
            width: f.size.width,
            height: f.size.height,
            scale: s.backingScaleFactor(),
        });
    }
    out
}

#[cfg(not(target_os = "macos"))]
pub fn screens() -> Vec<Screen> {
    Vec::new()
}

/// The saved geometry for the viewport builder, read before the window
/// exists. As in earlier releases, only a value that was never written
/// means a new install.
pub fn load(db_path: &std::path::Path) -> Start {
    let raw = claudette::db::Database::open(db_path)
        .and_then(|db| db.get_app_setting(KEY))
        .ok()
        .flatten();
    start(raw.as_deref(), &screens())
}

/// How the window opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    /// Nothing was ever saved: a new install fills the screen.
    First,
    /// What was saved can't be used: the default size, centered.
    Default,
    Restored(Restore),
}

fn start(raw: Option<&str>, screens: &[Screen]) -> Start {
    let Some(raw) = raw else { return Start::First };
    parse(raw).map_or(Start::Default, |s| Start::Restored(restore(&s, screens)))
}

/// Debounced saving from the frame loop.
#[derive(Debug)]
pub struct Tracker {
    started: Instant,
    last: Option<Observed>,
    changed_at: Option<Instant>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            last: None,
            changed_at: None,
        }
    }
}

impl Tracker {
    /// Feed this frame's window; returns the JSON to store once a change
    /// has been quiet for [`SAVE_DEBOUNCE`]. Also returns how long until it
    /// should be polled again (to schedule a repaint).
    pub fn frame(
        &mut self,
        now: Instant,
        observed: Option<Observed>,
        existing: Option<&str>,
    ) -> (Option<String>, Option<Duration>) {
        let Some(o) = observed.filter(|o| !o.minimized) else {
            return (None, None);
        };
        if self.last != Some(o) {
            let first = self.last.is_none();
            self.last = Some(o);
            if !first && now.duration_since(self.started) >= SETTLE {
                self.changed_at = Some(now);
            }
        }
        let Some(at) = self.changed_at else {
            return (None, None);
        };
        let quiet = now.duration_since(at);
        if quiet < SAVE_DEBOUNCE {
            return (None, Some(SAVE_DEBOUNCE - quiet));
        }
        self.changed_at = None;
        (Some(Self::json(&o, existing)), None)
    }

    /// The pending (or latest) state, for the save on exit.
    pub fn flush(&mut self, existing: Option<&str>) -> Option<String> {
        self.changed_at.take()?;
        self.last.map(|o| Self::json(&o, existing))
    }

    fn json(o: &Observed, existing: Option<&str>) -> String {
        let mut o = *o;
        if o.screen.is_none() {
            o.screen = screen_for(&o.bounds);
        }
        let next = build_next(existing.and_then(parse), &o);
        serde_json::to_string(&next).unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "window_state_tests.rs"]
mod tests;
