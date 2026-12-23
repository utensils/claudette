//! Pixel-matched ports of the refresh primitives in `components/ui/`:
//! `Button`, `Surface`, `StatTile`, `Switch`, `SegmentedControl`,
//! `LoadingLabel`, plus the chrome icon button used across sidebars.

use crate::ui::chrome::ControlHint;
use std::time::Instant;

use egui::{
    Color32, CornerRadius, FontId, Frame, Margin, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::format::format_elapsed;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;

pub fn radius(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

/// Styled text in one of the `--type-*` styles.
pub fn text(s: impl Into<String>, ty: Type, color: Color32) -> RichText {
    RichText::new(s.into())
        .font(ty.font())
        .color(color)
        .line_height(Some(ty.line_height()))
}

/// Text in an explicit font.
pub fn text_font(s: impl Into<String>, font: FontId, color: Color32) -> RichText {
    RichText::new(s.into()).font(font).color(color)
}

/// A non-selectable, non-wrapping label.
pub fn label(ui: &mut Ui, rich: RichText) -> Response {
    ui.add(egui::Label::new(rich).selectable(false).truncate())
}

/// The `--edge-highlight` top lip: `inset 0 1px 0 <color>`, inside the
/// 1px border and clear of the rounded corners.
pub fn paint_edge_highlight(painter: &egui::Painter, rect: Rect, r: f32, color: Color32) {
    if color.a() == 0 {
        return;
    }
    let y = rect.top() + 1.5;
    painter.hline(
        (rect.left() + r)..=(rect.right() - r),
        y,
        Stroke::new(1.0, color),
    );
}

/// Paint a 2px focus ring offset 2px outside `rect` (`:focus-visible`).
pub fn paint_focus_ring(painter: &egui::Painter, rect: Rect, r: f32, t: &ThemeTokens) {
    crate::ui::focus_ring::drawn(painter.ctx(), rect);
    painter.rect_stroke(
        rect.expand(2.0),
        radius(r + 2.0),
        Stroke::new(2.0, t.c.focus_ring),
        StrokeKind::Outside,
    );
}

// ---------------------------------------------------------------- Button

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Destructive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonSize {
    Sm,
    Md,
    Lg,
}

pub struct Button<'a> {
    label: &'a str,
    variant: ButtonVariant,
    size: ButtonSize,
    icon: Option<&'a str>,
    enabled: bool,
    max_width: Option<f32>,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            variant: ButtonVariant::Secondary,
            size: ButtonSize::Md,
            icon: None,
            enabled: true,
            max_width: None,
        }
    }

    pub fn primary(label: &'a str) -> Self {
        Self::new(label).variant(ButtonVariant::Primary)
    }

    pub fn ghost(label: &'a str) -> Self {
        Self::new(label).variant(ButtonVariant::Ghost)
    }

    pub fn variant(mut self, v: ButtonVariant) -> Self {
        self.variant = v;
        self
    }

    pub fn size(mut self, s: ButtonSize) -> Self {
        self.size = s;
        self
    }

    pub fn small(self) -> Self {
        self.size(ButtonSize::Sm)
    }

    pub fn icon(mut self, glyph: &'a str) -> Self {
        self.icon = Some(glyph);
        self
    }

    /// Constrain a single-line button and expose the full label on hover.
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn show(self, ui: &mut Ui, t: &ThemeTokens) -> Response {
        // The CSS padding and its 1px border.
        let (height, pad_x, font) = match self.size {
            ButtonSize::Lg => (36.0, 19.0, sans(13., Weight::Medium)),
            ButtonSize::Md => (32.0, 13.0, sans(Type::BodyStrong.size(), Weight::Medium)),
            ButtonSize::Sm => (26.0, 9.0, sans(Type::Caption.size(), Weight::Medium)),
        };
        // PLACEHOLDER so `painter.galley(.., fg)` below sets the colour; a
        // concrete colour here would win and ignore the variant's `fg`.
        let icon_w = if self.icon.is_some() { 14.0 } else { 0.0 };
        let gap = if self.icon.is_some() && !self.label.is_empty() {
            if self.size == ButtonSize::Lg { 6. } else { 4. }
        } else {
            0.0
        };
        // Welcome actions can occupy a whole narrow pane. Keep translated
        // labels readable and the entire hit target inside the card.
        let inset = pad_x * 2.0 + icon_w + gap;
        let galley = if self.size == ButtonSize::Lg {
            ui.painter().layout(
                self.label.to_string(),
                font,
                Color32::PLACEHOLDER,
                (ui.available_width() - inset).max(1.),
            )
        } else if let Some(width) = self.max_width {
            truncated(ui, self.label, font, Color32::PLACEHOLDER, width - inset)
        } else {
            ui.painter()
                .layout_no_wrap(self.label.to_string(), font, Color32::PLACEHOLDER)
        };
        let height = if self.size == ButtonSize::Lg {
            (galley.size().y + 14.).max(height)
        } else {
            height
        };
        let width = inset + galley.size().x;
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, resp) = ui.allocate_exact_size(vec2(width, height), sense);
        if !self.label.is_empty() {
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, self.enabled, self.label)
            });
        }
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let hovered = self.enabled && resp.hovered();
        let c = &t.c;
        let (bg, fg, border, edge) = match self.variant {
            ButtonVariant::Primary => (
                if hovered {
                    c.accent_dim
                } else {
                    c.accent_primary
                },
                c.on_accent,
                Color32::TRANSPARENT,
                false,
            ),
            ButtonVariant::Secondary if self.size == ButtonSize::Lg => {
                (Color32::TRANSPARENT, c.text_primary, c.divider, false)
            }
            ButtonVariant::Secondary => (c.surface_raised, c.text_primary, c.border_subtle, true),
            ButtonVariant::Ghost => (
                if hovered {
                    c.hover_bg
                } else {
                    Color32::TRANSPARENT
                },
                if hovered {
                    c.text_primary
                } else {
                    c.text_muted
                },
                Color32::TRANSPARENT,
                false,
            ),
            ButtonVariant::Destructive => {
                (c.surface_raised, c.status_stopped, c.border_subtle, true)
            }
        };
        let alpha = if self.enabled { 1.0 } else { 0.5 };
        let painter = ui.painter();
        let r = t.radii.md;
        painter.rect(
            rect,
            radius(r),
            bg.gamma_multiply(alpha),
            Stroke::new(1.0, border.gamma_multiply(alpha)),
            StrokeKind::Inside,
        );
        if hovered
            && matches!(
                self.variant,
                ButtonVariant::Secondary | ButtonVariant::Destructive
            )
        {
            painter.rect_filled(rect.shrink(1.0), radius(r - 1.0), c.hover_bg);
        }
        if edge {
            paint_edge_highlight(painter, rect, r, c.edge_highlight.gamma_multiply(alpha));
        }
        let content_w = icon_w + gap + galley.size().x;
        let mut x = rect.center().x - content_w / 2.0;
        let fg = if self.enabled || self.variant != ButtonVariant::Primary {
            fg.gamma_multiply(alpha)
        } else {
            // CSS fades the button as one: its label over the page, not
            // over the button's own faded fill.
            fg.lerp_to_gamma(c.app_bg, 0.5)
        };
        if let Some(glyph) = self.icon {
            let ir = Rect::from_min_size(pos2(x, rect.center().y - 7.0), Vec2::splat(14.0));
            icons::paint(painter, ir, glyph, fg);
            x += icon_w + gap;
        }
        let text_pos = pos2(x, rect.center().y - galley.size().y / 2.0);
        let resp = if galley.elided {
            resp.on_hover_text(self.label)
        } else {
            resp
        };
        painter.galley(text_pos, galley, fg);
        if resp.has_focus() {
            paint_focus_ring(painter, rect, r, t);
        }
        if self.enabled {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            resp
        }
    }
}

// --------------------------------------------------------- Icon buttons

/// Name a painted button for assistive technology; a pressed one is selected.
pub(crate) fn name_control(resp: &Response, name: &str, pressed: bool) {
    if name.is_empty() {
        return;
    }
    let enabled = resp.enabled();
    resp.widget_info(|| {
        if pressed {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, true, name)
        } else {
            egui::WidgetInfo::labeled(egui::Role::Button, enabled, name)
        }
    });
}

/// The accessible names one pass of `add` exposes.
#[cfg(test)]
pub(crate) fn accessible_names(mut add: impl FnMut(&mut Ui)) -> Vec<String> {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    ctx.enable_accesskit();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| add(ui));
    out.textures_delta.clear();
    out.platform_output
        .accesskit_update
        .expect("accesskit is enabled")
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().or_else(|| n.value()).map(str::to_owned))
        .collect()
}

/// Chrome icon button (`.dashboardBtn` / `.filterToggle` / `.footerBtn`):
/// `--text-dim` at rest, `--hover-bg` wash + `--text-muted` on hover,
/// `--selected-bg` + `--text-primary` when active.
pub fn icon_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    tooltip: &str,
    active: bool,
) -> Response {
    icon_button_sized(ui, t, glyph, tooltip, active, 16.0, 4.0)
}

pub fn icon_button_sized(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    tooltip: &str,
    active: bool,
    icon_size: f32,
    pad: f32,
) -> Response {
    let side = icon_size + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    name_control(&resp, tooltip, active);
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let (bg, fg) = if active {
            (t.c.selected_bg, t.c.text_primary)
        } else if hovered {
            (t.c.hover_bg, t.c.text_muted)
        } else {
            (Color32::TRANSPARENT, t.c.text_dim)
        };
        ui.painter().rect_filled(rect, radius(t.radii.sm), bg);
        let ir = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
        icons::paint(ui.painter(), ir, glyph, fg);
        if resp.has_focus() {
            paint_focus_ring(ui.painter(), rect, t.radii.sm, t);
        }
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if tooltip.is_empty() {
        resp
    } else {
        resp.control_hint(tooltip)
    }
}

// --------------------------------------------------------------- Surface

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Level 2: `--surface-raised` + border + edge highlight.
    Raised,
    /// Level 3: `--surface-overlay` + border + edge highlight + shadow.
    Overlay,
}

pub fn surface_frame(t: &ThemeTokens, level: Level, padding: f32) -> Frame {
    let pad = padding.round() as i8;
    let base = Frame::NONE
        .stroke(Stroke::new(1.0, t.c.border_subtle))
        .corner_radius(radius(t.radii.lg))
        .inner_margin(Margin::same(pad));
    match level {
        Level::Raised => base.fill(t.c.surface_raised),
        Level::Overlay => base.fill(t.c.surface_overlay).shadow(t.shadow_md.to_egui()),
    }
}

/// Show `add` inside a Surface card and paint its edge highlight.
pub fn surface<R>(
    ui: &mut Ui,
    t: &ThemeTokens,
    level: Level,
    padding: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    // Surfaces stack their content (CSS `flex-direction: column`) even when
    // placed inside a horizontal row, which a plain Frame would inherit.
    let inner = surface_frame(t, level, padding).show(ui, |ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), add)
            .inner
    });
    paint_edge_highlight(
        ui.painter(),
        inner.response.rect,
        t.radii.lg,
        t.c.edge_highlight,
    );
    inner
}

// -------------------------------------------------------------- StatTile

/// `StatTile`: caption, mono 28px metric, optional context line.
#[allow(
    dead_code,
    reason = "the dashboard paints its own tiles (charts, equal row heights)"
)]
pub fn stat_tile(
    ui: &mut Ui,
    t: &ThemeTokens,
    caption: &str,
    metric: &str,
    context: Option<&str>,
    width: f32,
) -> Response {
    let inner = surface(ui, t, Level::Raised, 16.0, |ui| {
        ui.set_width(width - 34.0);
        ui.spacing_mut().item_spacing.y = 8.0;
        label(ui, text(caption, Type::Caption, t.c.text_muted));
        label(ui, text(metric, Type::Metric, t.c.text_primary));
        if let Some(ctx) = context {
            label(
                ui,
                text_font(
                    ctx,
                    sans(Type::Caption.size(), Weight::Regular),
                    t.c.text_muted,
                ),
            );
        }
    });
    inner.response
}

// ---------------------------------------------------------------- Switch

/// The 36×20 pill toggle. On = `--text-primary` track (neutral, not coral).
#[allow(
    dead_code,
    reason = "design-system primitive; first boolean setting arrives in Phase 2"
)]
pub fn switch(ui: &mut Ui, t: &ThemeTokens, on: &mut bool) -> Response {
    switch_with_colors(ui, t, on, t.c.text_primary, t.c.text_dim)
}

pub fn switch_with_colors(
    ui: &mut Ui,
    t: &ThemeTokens,
    on: &mut bool,
    active_track: Color32,
    off_knob: Color32,
) -> Response {
    switch_colors(
        ui,
        t,
        on,
        [t.c.divider, active_track],
        [off_knob, t.c.app_bg],
        false,
    )
}

/// The plugin switches have their own track and knob tokens in Settings.
pub fn plugin_switch(ui: &mut Ui, t: &ThemeTokens, on: bool) -> bool {
    let mut value = on;
    switch_colors(
        ui,
        t,
        &mut value,
        [t.c.text_faint, t.c.accent_primary],
        [t.c.text_primary; 2],
        true,
    )
    .changed()
}

fn switch_colors(
    ui: &mut Ui,
    t: &ThemeTokens,
    on: &mut bool,
    tracks: [Color32; 2],
    knobs: [Color32; 2],
    knob_shadow: bool,
) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let anim = ui.ctx().animate_bool_with_time(
            resp.id,
            *on,
            crate::theme::motion::transition(ui.ctx()),
        );
        let track = lerp_color(tracks[0], tracks[1], anim);
        let knob_c = lerp_color(knobs[0], knobs[1], anim);
        let painter = ui.painter();
        painter.rect_filled(rect, radius(999.0), track);
        let center = pos2(rect.left() + 10.0 + 16.0 * anim, rect.center().y);
        // .mcpToggleKnob uses the small theme shadow on both ends.
        if knob_shadow {
            let knob = Rect::from_center_size(center, Vec2::splat(16.));
            painter.add(t.shadow_sm.to_egui().as_shape(knob, radius(8.)));
        }
        painter.circle_filled(center, 8.0, knob_c);
        if resp.has_focus() {
            paint_focus_ring(painter, rect, 10.0, t);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn lerp_color(a: Color32, b: Color32, f: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
    Color32::from_rgba_premultiplied(
        l(a.r(), b.r()),
        l(a.g(), b.g()),
        l(a.b(), b.b()),
        l(a.a(), b.a()),
    )
}

// ------------------------------------------------------ SegmentedControl

/// `SegmentedControl`: the selected option is a raised surface, not coral.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut T,
    options: &[(T, &str)],
) -> Response {
    let font = sans(Type::Caption.size(), Weight::Medium);
    let galleys: Vec<_> = options
        .iter()
        .map(|(_, l)| {
            ui.painter()
                .layout_no_wrap(l.to_string(), font.clone(), Color32::PLACEHOLDER)
        })
        .collect();
    segmented_labels(ui, t, value, options, galleys)
}

/// As segmented, with premeasured labels for mixed fonts and constrained widths.
pub fn segmented_labels<T: PartialEq + Copy>(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut T,
    options: &[(T, &str)],
    galleys: Vec<std::sync::Arc<egui::Galley>>,
) -> Response {
    debug_assert_eq!(options.len(), galleys.len());
    let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 24.0).collect();
    let total = widths.iter().sum::<f32>() + 2.0 * (options.len().saturating_sub(1)) as f32 + 6.0;
    let (rect, mut resp) = ui.allocate_exact_size(vec2(total, 32.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(
        rect,
        radius(t.radii.md),
        t.c.sidebar_bg,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 3.0;
    for (i, ((opt, label), galley)) in options.iter().zip(galleys).enumerate() {
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(widths[i], 26.0));
        let id = resp.id.with(i);
        let chosen = *value == *opt || (i == 0 && options.iter().all(|(o, _)| o != value));
        let seg = ui
            .interact(r, id, super::roving::sense(ui, id, chosen))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let seg = if galley.elided {
            seg.control_hint(*label)
        } else {
            seg
        };
        let selected = *value == *opt;
        seg.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, *label));
        let (bg, fg) = if selected {
            (t.c.surface_raised, t.c.text_primary)
        } else if seg.hovered() {
            (t.c.hover_bg, t.c.text_primary)
        } else {
            (Color32::TRANSPARENT, t.c.text_muted)
        };
        if selected {
            painter.add(t.shadow_sm.to_egui().as_shape(r, radius(t.radii.sm)));
        }
        painter.rect_filled(r, radius(t.radii.sm), bg);
        if selected {
            paint_edge_highlight(&painter, r, t.radii.sm, t.c.edge_highlight);
        }
        painter.galley(
            pos2(
                r.center().x - galley.size().x / 2.0,
                r.center().y - galley.size().y / 2.0,
            ),
            galley,
            fg,
        );
        if seg.clicked() && !selected {
            *value = *opt;
            resp.mark_changed();
        }
        x += widths[i] + 2.0;
    }
    let ids: Vec<_> = (0..options.len()).map(|i| resp.id.with(i)).collect();
    if let Some(next) = super::roving::arrows(ui, &ids)
        && *value != options[next].0
    {
        *value = options[next].0;
        resp.mark_changed();
    }
    resp
}

// ---------------------------------------------------------- LoadingLabel

/// A word, then the elapsed time in mono once a second has passed. No spinner.
pub fn loading_label(ui: &mut Ui, t: &ThemeTokens, label_text: &str, started: Instant) -> Response {
    let secs = started.elapsed().as_secs();
    let resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            label(ui, text(label_text, Type::Body, t.c.text_muted));
            if secs >= 1 {
                label(
                    ui,
                    text_font(
                        format_elapsed(secs),
                        mono(Type::Body.size(), Weight::Regular),
                        t.c.text_dim,
                    ),
                );
            }
        })
        .response;
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(
            1000 - (started.elapsed().as_millis() % 1000) as u64,
        ));
    resp
}

// ---------------------------------------------------------------- Badges

/// A horizontal 1px divider across the available width.
pub fn divider(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, color));
}

/// Lay out single-line text, ellipsized to `max_width` (`text-overflow: ellipsis`).
pub fn truncated(
    ui: &Ui,
    s: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerp_endpoints() {
        let a = Color32::from_rgb(0, 0, 0);
        let b = Color32::from_rgb(200, 100, 50);
        assert_eq!(lerp_color(a, b, 0.0), a);
        assert_eq!(lerp_color(a, b, 1.0), b);
    }
}
