//! How the composer shows its state: shell mode, `ultrathink`, collapsed
//! pastes, plan mode, files dragged over it, and its height.
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Color32, CornerRadius, CursorIcon, Galley, Id, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use crate::chat_state::PastedBlock;
use crate::chat_state::input::{paste_tokens, ultrathink};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::radius;
use crate::view_state::{COMPOSER_MAX, COMPOSER_MIN};

/// `.inputShellMode { padding-left: 104px }`.
pub(super) const SHELL_LEFT: f32 = 104.;

/// `--ultrathink-*` and `--ultrathink-*-shimmer` from `assets/ui/theme.css`.
fn rainbow_palette() -> &'static [(Color32, Color32); 7] {
    static PALETTE: std::sync::OnceLock<[(Color32, Color32); 7]> = std::sync::OnceLock::new();
    PALETTE.get_or_init(|| {
        let vars = crate::theme::css::Stylesheet::embedded().cascade(crate::theme::DEFAULT_DARK);
        let pair = |name: &str| {
            let base = vars
                .color(&format!("ultrathink-{name}"))
                .map_or(Color32::TRANSPARENT, crate::theme::css::Rgba::to_color32);
            let shimmer = vars
                .color(&format!("ultrathink-{name}-shimmer"))
                .map_or(base, crate::theme::css::Rgba::to_color32);
            (base, shimmer)
        };
        [
            pair("red"),
            pair("orange"),
            pair("yellow"),
            pair("green"),
            pair("blue"),
            pair("indigo"),
            pair("violet"),
        ]
    })
}

/// The rainbow's colour for a letter; `glow` runs 0..=1 through the shimmer.
pub(crate) fn rainbow(letter: usize, glow: f32) -> Color32 {
    let palette = rainbow_palette();
    let (base, bright) = palette[letter % palette.len()];
    base.lerp_to_gamma(bright, glow)
}

/// CSS `saturate()`.
pub(super) fn saturate(c: Color32, amount: f32) -> Color32 {
    let grey = 0.213 * c.r() as f32 + 0.715 * c.g() as f32 + 0.072 * c.b() as f32;
    let mix = |v: u8| (grey + (v as f32 - grey) * amount).round() as u8;
    Color32::from_rgba_premultiplied(mix(c.r()), mix(c.g()), mix(c.b()), c.a())
}

/// The draft with its marks. A shell command has none.
pub(super) fn layout(
    ui: &Ui,
    t: &ThemeTokens,
    text: &str,
    pasted: &[PastedBlock],
    shell: bool,
    font: egui::FontId,
    width: f32,
) -> Arc<Galley> {
    let plain = TextFormat {
        line_height: Some(super::LINE_H),
        ..TextFormat::simple(font, t.c.text_primary)
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let mut marks: Vec<(std::ops::Range<usize>, TextFormat)> = Vec::new();
    if !shell {
        let token = TextFormat {
            background: t.c.surface_raised,
            color: t.c.text_muted,
            ..plain.clone()
        };
        let tokens = paste_tokens(text, pasted);
        // `ultrathink-shimmer`: 1.8s, ease-in-out.
        let time = ui.input(|i| i.time);
        let still = crate::theme::motion::still(ui.ctx());
        let glow = if still {
            0.
        } else {
            0.5 - 0.5 * (time * std::f64::consts::TAU / 1.8).cos()
        };
        for word in ultrathink(text) {
            if tokens.iter().any(|t| t.contains(&word.start)) {
                continue;
            }
            for (i, at) in word.enumerate() {
                let color = rainbow(i, glow as f32);
                marks.push((
                    at..at + 1,
                    TextFormat {
                        color,
                        ..plain.clone()
                    },
                ));
            }
            if !still {
                let frame = std::time::Duration::from_millis(50);
                ui.ctx().request_repaint_after(frame);
            }
        }
        marks.extend(tokens.into_iter().map(|r| (r, token.clone())));
        marks.sort_by_key(|m| m.0.start);
    }
    let mut at = 0;
    for (range, format) in marks {
        job.append(&text[at..range.start], 0., plain.clone());
        at = range.end;
        job.append(&text[range], 0., format);
    }
    job.append(&text[at..], 0., plain);
    ui.fonts_mut(|f| f.layout_job(job))
}

/// `.inputAreaShell`: the card's border and glow while a command is typed.
pub(super) fn card(ui: &Ui, t: &ThemeTokens, card: Rect, focused: bool) {
    let c = t.c.status_running;
    let glow = egui::Shadow {
        offset: [0, 8],
        blur: 22,
        spread: 0,
        color: c.gamma_multiply(0.12),
    };
    ui.painter().add(glow.as_shape(card, radius(t.radii.xl)));
    let border = c.gamma_multiply(if focused { 0.72 } else { 0.5 });
    let stroke = Stroke::new(1., border);
    let fill = t.c.chat_input_bg;
    ui.painter()
        .rect(card, radius(t.radii.xl), fill, stroke, StrokeKind::Inside);
}

/// The card's rounding, where the wash is the first thing in it.
fn top_corners(t: &ThemeTokens, input: Rect, card: Rect) -> CornerRadius {
    if input.top() - card.top() > 2. {
        return CornerRadius::ZERO;
    }
    let r = radius(t.radii.xl - 1.);
    CornerRadius { sw: 0, se: 0, ..r }
}

/// `.inputTextWrapShell` and `.inputModePrefix`: the wash and the `! Shell` tag.
pub(super) fn shell_tag(ui: &Ui, t: &ThemeTokens, input: Rect, card: Rect) {
    let c = t.c.status_running;
    let p = ui.painter().with_clip_rect(input);
    p.rect_filled(input, top_corners(t, input, card), c.gamma_multiply(0.04));
    let size = Type::Meta.size();
    let bang = p.layout_no_wrap("!".into(), mono(size, Weight::Bold), c);
    let name = crate::i18n::t("chat", "shell_mode_label");
    let name = p.layout_no_wrap(name.into(), sans(size, Weight::SemiBold), c);
    let width = 7. + 14. + 5. + bang.size().x + 5. + name.size().x + 7.;
    let width = width.min(SHELL_LEFT - 18.);
    let tag = Rect::from_min_size(input.min + vec2(14., 12.), vec2(width, 24.));
    let stroke = Stroke::new(1., c.gamma_multiply(0.35));
    let fill = t.c.chat_input_bg;
    p.rect(tag, radius(t.radii.md), fill, stroke, StrokeKind::Inside);
    let icon = Rect::from_center_size(tag.left_center() + vec2(14., 0.), vec2(14., 14.));
    icons::paint(&p, icon, "terminal", c);
    let mut x = icon.right() + 5.;
    for g in [bang, name] {
        let size = g.size();
        p.galley(pos2(x, tag.center().y - size.y / 2.), g, c);
        x += size.x + 5.;
    }
}

/// `.inputPlanMode`: a wash and a dashed line under the text.
pub(super) fn plan(ui: &Ui, t: &ThemeTokens, input: Rect, card: Rect) {
    let c = t.c.accent_primary;
    ui.painter()
        .rect_filled(input, top_corners(t, input, card), c.gamma_multiply(0.04));
    let line = [
        input.left_bottom() - vec2(0., 1.),
        input.right_bottom() - vec2(0., 1.),
    ];
    let stroke = Stroke::new(2., c.gamma_multiply(0.5));
    ui.painter()
        .extend(Shape::dashed_line(&line, stroke, 6., 4.));
}

/// `.inputDragActive`: files are held over the window.
pub(super) fn drop_target(ui: &Ui, t: &ThemeTokens, card: Rect) {
    if ui.input(|i| i.raw.hovered_files.is_empty()) {
        return;
    }
    let c = t.c.accent_primary;
    let p = ui.painter();
    p.rect_filled(card, radius(t.radii.xl), c.gamma_multiply(0.04));
    let r = card.shrink(1.);
    let corners = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    p.extend(Shape::dashed_line(&corners, Stroke::new(2., c), 6., 4.));
}

/// The height the user gave the editor, within half of the pane.
pub(super) fn chosen_height(s: &AppState, pane: f32) -> f32 {
    let max = (pane / 2.).clamp(COMPOSER_MIN, COMPOSER_MAX);
    s.composer_height.clamp(COMPOSER_MIN, max)
}

/// Drag the card's top edge. The height is saved when the drag ends.
pub(super) fn resize(ui: &Ui, s: &mut AppState, t: &ThemeTokens, card: Rect, editor: f32) {
    let edge = Rect::from_min_max(
        card.left_top() - vec2(0., 3.),
        card.right_top() + vec2(0., 3.),
    );
    let id = Id::unique("composer-resize");
    let resp = ui.interact(edge, id, Sense::DRAG);
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        let line = Stroke::new(1., t.c.accent_primary);
        let x = card.x_range().shrink(t.radii.xl);
        ui.painter().hline(x, card.top(), line);
    }
    if resp.drag_started() {
        ui.data_mut(|d| d.insert_temp(id, editor));
    }
    if let (true, Some(start), Some(moved)) = (
        resp.dragged(),
        ui.data(|d| d.get_temp::<f32>(id)),
        resp.total_drag_delta(),
    ) {
        s.composer_height = (start - moved.y).clamp(COMPOSER_MIN, COMPOSER_MAX);
    }
    if resp.drag_stopped() {
        save_height(s);
    }
}

fn save_height(s: &mut AppState) {
    const KEY: &str = "view:state";
    // Without a saved layout yet, start one.
    let raw = s
        .settings
        .get(KEY)
        .map_or(r#"{"version":1}"#, String::as_str);
    if let Some(json) = crate::view_state::with(Some(raw), &[("composerHeight", s.composer_height)])
    {
        s.set_setting(KEY, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_height_is_kept_and_fits_half_the_pane() {
        let mut s = AppState::default();
        assert_eq!(chosen_height(&s, 800.), 52.);
        s.composer_height = 500.;
        assert_eq!(chosen_height(&s, 800.), 400.);
        assert_eq!(chosen_height(&s, 60.), 52.);
        save_height(&mut s);
        s.composer_height = 52.;
        s.apply_view_state();
        assert_eq!(s.composer_height, 500.);
    }
}
