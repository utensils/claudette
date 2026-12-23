//! Map `ThemeTokens` onto egui's `Style`, so stock widgets (text edits,
//! sliders, scroll bars, menus) read as Claudette rather than default egui.
//! Coral never appears here: the accent budget is spent by our own
//! primitives (primary CTA, running status, one data highlight).

use egui::style::{ScrollStyle, Selection, WidgetVisuals, Widgets};
use egui::{Color32, CornerRadius, Stroke, Style, TextStyle, Visuals};

use super::fonts::{Type, Weight, mono, sans};
use super::tokens::ThemeTokens;

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

fn widget(
    bg: Color32,
    weak_bg: Color32,
    border: Color32,
    fg: Color32,
    radius: f32,
) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: weak_bg,
        bg_stroke: Stroke::new(1.0, border),
        corner_radius: cr(radius),
        fg_stroke: Stroke::new(1.0, fg),
        expansion: 0.0,
    }
}

pub fn visuals(t: &ThemeTokens) -> Visuals {
    let c = &t.c;
    let mut v = if t.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.dark_mode = t.dark;
    if t.dark && !cfg!(target_os = "macos") {
        // egui thickens light text to the weight macOS gives it. Browsers on
        // Linux and Windows, and so the design, draw it thinner.
        v.text_options.color_transfer_function =
            egui::epaint::FontColorTransferFunction::Gamma(0.9);
    }
    v.override_text_color = None;
    // Placeholders: egui ignores the colour a hint is given.
    v.weak_text_color = Some(c.text_dim);
    v.widgets = Widgets {
        noninteractive: widget(
            c.sidebar_bg,
            c.sidebar_bg,
            c.divider,
            c.text_primary,
            t.radii.md,
        ),
        inactive: widget(
            c.surface_raised,
            Color32::TRANSPARENT,
            c.border_subtle,
            c.text_muted,
            t.radii.md,
        ),
        hovered: widget(
            c.surface_raised,
            c.hover_bg,
            c.border_subtle,
            c.text_primary,
            t.radii.md,
        ),
        active: widget(
            c.surface_overlay,
            c.hover_bg,
            c.text_faint,
            c.text_primary,
            t.radii.md,
        ),
        open: widget(
            c.surface_overlay,
            c.hover_bg,
            c.border_subtle,
            c.text_primary,
            t.radii.md,
        ),
    };
    v.selection = Selection {
        // Text selection: the subtle selected wash, not a blue bar.
        bg_fill: c.terminal_selection,
        stroke: Stroke::new(1.0, c.text_primary),
    };
    v.hyperlink_color = c.accent_text;
    v.faint_bg_color = c.hover_bg_subtle;
    v.extreme_bg_color = c.chat_input_bg;
    v.text_edit_bg_color = Some(c.chat_input_bg);
    v.code.bg_color = c.hover_bg;
    v.warn_fg_color = c.accent_warning;
    v.error_fg_color = c.status_stopped;
    v.window_corner_radius = cr(t.radii.xl);
    v.window_shadow = t.shadow_lg.to_egui();
    v.window_fill = c.surface_overlay;
    v.window_stroke = Stroke::new(1.0, c.border_subtle);
    v.menu_corner_radius = cr(t.radii.lg);
    v.panel_fill = c.app_bg;
    v.popup_shadow = t.shadow_md.to_egui();
    v.text_cursor.stroke = Stroke::new(1.5, c.text_primary);
    // A steady caret. egui blinks it by scheduling a repaint every 0.5 s
    // while a text field has focus, which is a full-window frame twice a
    // second whenever the composer is focused and idle (measured idle CPU).
    v.text_cursor.blink = false;
    v.button_frame = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.image_loading_spinners = false;
    v
}

/// Apply theme + type scale to a `Style`.
pub fn apply(style: &mut Style, t: &ThemeTokens) {
    style.visuals = visuals(t);
    style.text_styles = [
        (TextStyle::Small, Type::Micro.font()),
        (TextStyle::Body, Type::Body.font()),
        (
            TextStyle::Button,
            sans(Type::BodyStrong.size(), Weight::Medium),
        ),
        (TextStyle::Heading, Type::Title.font()),
        (
            TextStyle::Monospace,
            mono(Type::Code.size(), Weight::Regular),
        ),
    ]
    .into();
    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(8.0, 4.0);
    s.button_padding = egui::vec2(12.0, 6.0);
    s.interact_size = egui::vec2(24.0, 24.0);
    s.window_margin = egui::Margin::same(16);
    s.menu_margin = egui::Margin::same(4);
    // Thin, floating scrollbars: `--scrollbar-size: 8px`, thumb = hover-bg.
    let mut scroll = ScrollStyle::thin();
    scroll.bar_width = t.layout.scrollbar_size;
    scroll.floating_width = 2.0;
    scroll.floating_allocated_width = 0.0;
    scroll.bar_inner_margin = 2.0;
    scroll.bar_outer_margin = 2.0;
    scroll.dormant_handle_opacity = 0.0;
    scroll.active_handle_opacity = 0.8;
    scroll.interact_handle_opacity = 1.0;
    scroll.dormant_background_opacity = 0.0;
    scroll.active_background_opacity = 0.0;
    scroll.interact_background_opacity = 0.0;
    s.scroll = scroll;
    style.interaction.selectable_labels = false;
    style.animation_time = 0.12; // --transition-fast
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_does_not_blink() {
        // A blinking caret costs two full-window repaints a second while
        // the composer is focused; idle must stay at zero frames.
        for id in [crate::theme::DEFAULT_DARK, crate::theme::DEFAULT_LIGHT] {
            let t = crate::theme::ThemeRegistry::load().get(id);
            assert!(!visuals(&t).text_cursor.blink, "{id}");
        }
    }
}
