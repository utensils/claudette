//! Redraws only the parts of the window that changed.
//!
//! egui describes the whole window every frame, and eframe's renderers paint
//! all of it. Here each frame's shapes are compared with the last frame's
//! (`plan`), and only the difference is tessellated, uploaded, painted and
//! handed to the compositor (`paint`). A frame that looks like the last one is
//! not shown at all. Without a GPU the CPU paints (`raster`, `soft`), and a
//! pane that scrolled is moved, not painted again.
//!
//! On macOS (Metal) a frame is painted whole or, if nothing changed, not at all
//! (`unchanged`).
//!
//! `CLAUDETTE_REPAINT=full` paints everything every frame, for comparison.
//! With `CLAUDETTE_REPAINT=check` (debug builds and the `debug-server`
//! feature) every frame is also painted in full and compared pixel by pixel.
//! `soft`, `canvas` and `gl` pick a way to paint (`paint` lists them).

// Metal only needs to know whether two frames look alike.
#![cfg_attr(target_os = "macos", allow(dead_code))]

mod frames;
mod item;
mod plan;
mod rect;
#[cfg(any(target_os = "macos", test))]
mod unchanged;

#[cfg(not(target_os = "macos"))]
mod canvas;
#[cfg(all(
    not(target_os = "macos"),
    any(debug_assertions, feature = "debug-server")
))]
mod check;
#[cfg(not(target_os = "macos"))]
mod paint;
#[cfg(target_os = "linux")]
mod raster;
#[cfg(target_os = "linux")]
mod soft;

#[cfg(any(test, debug_assertions, feature = "debug-server"))]
mod scene;
#[cfg(all(test, target_os = "linux"))]
mod scene_tests;
#[cfg(test)]
mod shape_cache_tests;

#[cfg(not(target_os = "macos"))]
pub use paint::Repainter;
#[cfg(target_os = "macos")]
pub use {frames::Look, unchanged::Unchanged};
