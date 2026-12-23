//! macOS window chrome: inset the native traffic lights to x 16, y 28.
//!
//! This is tao's `inset_traffic_lights` (`platform_impl/macos/view.rs`):
//! grow the title-bar container to `button height + y` and place the three
//! buttons at `x + i * spacing`. AppKit resets the layout on resize, full
//! screen and key changes, and tao re-applies it from `drawRect:`. We check
//! once per painted frame, but only call the frame setters when AppKit has
//! actually moved something. Setting a view's frame, even to the same value,
//! dirties the title-bar layout and joins Core Animation's implicit
//! transaction, which is extra AppKit work in every frame of a 120 Hz
//! scroll.

/// Where the traffic lights sit in the custom title bar.
pub const TRAFFIC_LIGHT_X: f64 = 16.0;
pub const TRAFFIC_LIGHT_Y: f64 = 28.0;

#[cfg(target_os = "macos")]
pub fn inset_traffic_lights(frame: &eframe::Frame, x: f64, y: f64) -> bool {
    use objc2_app_kit::{NSView, NSWindowButton};
    use objc2_foundation::MainThreadMarker;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    // AppKit views may only be touched on the main thread; eframe calls
    // `App::ui` there, but check rather than assume.
    if MainThreadMarker::new().is_none() {
        return false;
    }
    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return false;
    };
    // SAFETY: winit hands out a valid, retained `NSView` for the window's
    // lifetime, and we are on the main thread (checked above).
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else {
        return false;
    };
    let (Some(close), Some(mini), Some(zoom)) = (
        window.standardWindowButton(NSWindowButton::CloseButton),
        window.standardWindowButton(NSWindowButton::MiniaturizeButton),
        window.standardWindowButton(NSWindowButton::ZoomButton),
    ) else {
        return false;
    };
    // SAFETY: main thread (checked above); the buttons live in AppKit's
    // title-bar container view for as long as the window exists.
    let Some(container) = (unsafe { close.superview() }).and_then(|v| unsafe { v.superview() })
    else {
        return false;
    };
    let close_rect = close.frame();
    let bar_h = close_rect.size.height + y;
    let current = container.frame();
    let mut bar = current;
    bar.size.height = bar_h;
    bar.origin.y = window.frame().size.height - bar_h;
    if needs_move(current.size.height, bar.size.height)
        || needs_move(current.origin.y, bar.origin.y)
    {
        container.setFrame(bar);
    }
    let spacing = mini.frame().origin.x - close_rect.origin.x;
    for (i, button) in [close, mini, zoom].iter().enumerate() {
        let mut origin = button.frame().origin;
        let want = x + i as f64 * spacing;
        if needs_move(origin.x, want) {
            origin.x = want;
            button.setFrameOrigin(origin);
        }
    }
    true
}

/// Whether a frame coordinate differs from its target by more than float
/// noise (AppKit stores frames as `f64` points).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn needs_move(current: f64, want: f64) -> bool {
    (current - want).abs() > 0.01
}

#[cfg(not(target_os = "macos"))]
pub fn inset_traffic_lights(_frame: &eframe::Frame, _x: f64, _y: f64) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::needs_move;

    #[test]
    fn frame_setters_skip_unchanged_geometry() {
        assert!(!needs_move(16.0, 16.0));
        assert!(!needs_move(28.000_001, 28.0));
        assert!(needs_move(7.0, 16.0));
        assert!(needs_move(16.0, 36.0));
    }
}
