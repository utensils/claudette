//! Shortcut badges shown while ⌘ (Ctrl elsewhere) is held alone
//! (`metaKeyHeld`): after half a second they fade in over half a second, so
//! a quick chord never flashes them. Any other key hides them until the
//! modifier is released.

use egui::{Color32, Context, Event, Id, Rect, Stroke, StrokeKind, Ui};

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;

const DELAY: f64 = 0.5;
const FADE: f64 = 0.5;

#[derive(Debug, Clone, Copy, Default)]
enum Hold {
    #[default]
    Up,
    Since(f64),
    /// Another key or modifier joined in.
    Spoiled,
}

fn id() -> Id {
    Id::unique("shortcut-badge-hold")
}

fn is_primary_modifier_key(key: egui::Key) -> bool {
    if cfg!(target_os = "macos") {
        matches!(key, egui::Key::SuperLeft | egui::Key::SuperRight)
    } else {
        matches!(key, egui::Key::ControlLeft | egui::Key::ControlRight)
    }
}

/// Once per frame, before the badges are drawn.
pub fn watch(ctx: &Context) {
    let (command, other, chord, focused, now) = ctx.input(|i| {
        // egui 0.38 surfaces modifier presses as `Event::Key` too
        // (`SuperLeft`/`SuperRight` on macOS, `ControlLeft`/`ControlRight`
        // elsewhere), so ignore the held primary modifier key itself.
        let chord = i.events.iter().any(|e| match e {
            Event::Key {
                key, pressed: true, ..
            } => !is_primary_modifier_key(*key),
            Event::Copy | Event::Cut | Event::Paste(_) => true,
            _ => false,
        });
        let m = i.modifiers;
        let other = m.shift || m.alt || (cfg!(target_os = "macos") && m.ctrl);
        (m.command, other, chord, i.focused, i.time)
    });
    let was: Hold = ctx.data(|d| d.get_temp(id())).unwrap_or_default();
    let next = match was {
        _ if !command || !focused => Hold::Up,
        _ if other || chord => Hold::Spoiled,
        Hold::Up => Hold::Since(now),
        held => held,
    };
    ctx.data_mut(|d| d.insert_temp(id(), next));
    if let Hold::Since(start) = next {
        let until = start + DELAY - now;
        if until > 0. {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(until));
        } else if opacity(ctx) < 1. {
            ctx.request_repaint();
        }
    }
}

/// How visible the badges are, 0 to 1.
pub fn opacity(ctx: &Context) -> f32 {
    let Some(Hold::Since(start)) = ctx.data(|d| d.get_temp(id())) else {
        return 0.;
    };
    let shown = ctx.input(|i| i.time) - start - DELAY;
    if shown < 0. {
        0.
    } else if crate::theme::motion::still(ctx) {
        1.
    } else {
        (shown / FADE).min(1.) as f32
    }
}

/// Lays `keys` over an icon button (`.shortcut-badge` in `PanelToggles`),
/// fading the icon out under it.
pub fn over(ui: &Ui, t: &ThemeTokens, button: Rect, keys: &str) {
    let alpha = opacity(ui.ctx());
    if alpha <= 0. || keys.is_empty() {
        return;
    }
    let mut p = ui.painter().clone();
    p.multiply_opacity(alpha);
    let galley = p.layout_no_wrap(
        keys.to_owned(),
        sans(10., Weight::Regular),
        t.c.accent_primary,
    );
    let badge_w = button.width().max(galley.size().x + 10.);
    let badge = Rect::from_center_size(button.center(), egui::vec2(badge_w, button.height()));
    let corner = radius(6.);
    p.rect_filled(badge, corner, t.c.app_bg);
    let rgb = t.c.accent_primary;
    let border = Color32::from_rgba_unmultiplied(rgb.r(), rgb.g(), rgb.b(), 64);
    p.rect(
        badge,
        corner,
        t.c.accent_bg_strong,
        Stroke::new(1., border),
        StrokeKind::Inside,
    );
    p.galley(
        badge.center() - galley.size() * 0.5,
        galley,
        t.c.accent_primary,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers, RawInput};

    fn frame(ctx: &Context, time: f64, modifiers: Modifiers, events: Vec<Event>) -> f32 {
        let input = RawInput {
            time: Some(time),
            events: std::iter::once(Event::ModifiersChanged(modifiers))
                .chain(events)
                .collect(),
            focused: true,
            ..Default::default()
        };
        let mut alpha = 0.;
        let mut out = ctx.run_ui(input, |ui| {
            watch(ui.ctx());
            alpha = opacity(ui.ctx());
        });
        out.textures_delta.clear();
        alpha
    }

    fn key(k: Key) -> Event {
        Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }
    }

    #[test]
    fn a_held_modifier_fades_the_badges_in_and_a_chord_hides_them() {
        let ctx = Context::default();
        let cmd = Modifiers::COMMAND;
        assert_eq!(frame(&ctx, 1.0, cmd, vec![]), 0.);
        assert_eq!(frame(&ctx, 1.4, cmd, vec![]), 0.);
        assert!((frame(&ctx, 1.75, cmd, vec![]) - 0.5).abs() < 0.01);
        assert_eq!(frame(&ctx, 2.1, cmd, vec![]), 1.);
        assert_eq!(frame(&ctx, 2.2, cmd, vec![key(Key::B)]), 0.);
        assert_eq!(frame(&ctx, 4.0, cmd, vec![]), 0., "until released");
        assert_eq!(frame(&ctx, 4.1, Modifiers::NONE, vec![]), 0.);
        frame(&ctx, 4.2, cmd, vec![]);
        assert_eq!(frame(&ctx, 6.0, cmd, vec![]), 1.);
        assert_eq!(frame(&ctx, 6.1, cmd | Modifiers::SHIFT, vec![]), 0.);
    }

    #[test]
    fn reduced_motion_skips_the_fade() {
        let ctx = Context::default();
        crate::theme::motion::set(&ctx, true);
        frame(&ctx, 1.0, Modifiers::COMMAND, vec![]);
        assert_eq!(frame(&ctx, 1.51, Modifiers::COMMAND, vec![]), 1.);
    }

    #[test]
    fn primary_modifier_key_event_from_egui_winit_does_not_spoil_hold() {
        let ctx = Context::default();
        let primary = if cfg!(target_os = "macos") {
            Key::SuperLeft
        } else {
            Key::ControlLeft
        };
        assert_eq!(frame(&ctx, 1.0, Modifiers::COMMAND, vec![key(primary)]), 0.);
        assert!((frame(&ctx, 1.75, Modifiers::COMMAND, vec![]) - 0.5).abs() < 0.01);
        assert_eq!(frame(&ctx, 2.1, Modifiers::COMMAND, vec![]), 1.);
    }
}
