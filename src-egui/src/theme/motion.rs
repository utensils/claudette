//! The system's "Reduce motion" choice (`prefers-reduced-motion`): pulses,
//! blinks and slides hold still, and streamed text appears as it arrives.
//! Read at launch and whenever the window gets the focus back.

use egui::{Context, Id};

/// `--transition-fast`.
const FAST: f32 = 0.12;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Motion {
    still: bool,
    focused: bool,
}

fn id() -> Id {
    Id::unique("reduce-motion")
}

fn get(ctx: &Context) -> Motion {
    ctx.data(|d| d.get_temp(id())).unwrap_or_default()
}

/// Whether to hold still.
pub fn still(ctx: &Context) -> bool {
    get(ctx).still
}

/// How long a transition takes.
pub fn transition(ctx: &Context) -> f32 {
    if still(ctx) { 0. } else { FAST }
}

pub fn set(ctx: &Context, still: bool) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Motion>(id()).still = still);
    restyle(ctx);
    ctx.request_repaint();
}

/// After a theme change, which brings its own timing.
pub fn restyle(ctx: &Context) {
    let time = transition(ctx);
    ctx.global_style_mut(|s| s.animation_time = time);
}

/// Once per frame.
pub fn watch(ctx: &Context) {
    let focused = ctx.input(|i| i.focused);
    let known = ctx.data(|d| d.get_temp::<Motion>(id()));
    if known.is_some_and(|m| m.focused == focused) {
        return;
    }
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Motion>(id()).focused = focused);
    if focused || known.is_none() {
        read(ctx);
    }
}

#[cfg(target_os = "macos")]
fn read(ctx: &Context) {
    let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
    let still = workspace.accessibilityDisplayShouldReduceMotion();
    if still != self::still(ctx) {
        set(ctx, still);
    }
}

#[cfg(windows)]
fn read(ctx: &Context) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut on: i32 = 1;
    // SAFETY: the call writes one BOOL to `on`, which outlives it.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    let still = ok != 0 && on == 0;
    if still != self::still(ctx) {
        set(ctx, still);
    }
}

/// GNOME's setting, which WebKitGTK reads too. Asked off the UI thread.
#[cfg(not(any(target_os = "macos", windows)))]
fn read(ctx: &Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut ask = claudette::process::command("gsettings");
        ask.args(["get", "org.gnome.desktop.interface", "enable-animations"]);
        let Ok(out) = ask.as_std_mut().output() else {
            return;
        };
        let still = out.stdout.trim_ascii() == b"false";
        if still != self::still(&ctx) {
            set(&ctx, still);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stillness_outlives_a_theme_change() {
        let ctx = Context::default();
        assert_eq!((still(&ctx), transition(&ctx)), (false, FAST));
        set(&ctx, true);
        assert_eq!(ctx.global_style().animation_time, 0.);
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_LIGHT);
        ctx.global_style_mut(|s| crate::theme::visuals::apply(s, &t));
        restyle(&ctx);
        assert_eq!(ctx.global_style().animation_time, 0.);
        set(&ctx, false);
        assert_eq!(ctx.global_style().animation_time, FAST);
    }
}
