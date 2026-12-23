//! The cards' buttons: `.approveBtn` rows of equal width, which grow to keep a
//! long provider label whole, and the outline `.feedbackBtn` / `.denyBtn`.
use super::*;

pub(super) const HEIGHT: f32 = 38.;
const GAP: f32 = 8.;

#[derive(Clone, Copy)]
pub(super) enum Style {
    Primary,
    Secondary,
}

pub(super) struct Decision<'a> {
    pub key: &'static str,
    pub label: &'a str,
    pub help: &'a str,
    pub style: Style,
}

#[allow(clippy::too_many_arguments)]
fn button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    label: &str,
    galley: std::sync::Arc<egui::Galley>,
    (fg, bg, border): (Color32, Color32, Color32),
    enabled: bool,
    t: &ThemeTokens,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    let painter = ui.painter();
    painter.rect(
        rect,
        radius(8.),
        bg,
        Stroke::new(1., border),
        StrokeKind::Inside,
    );
    painter.galley(
        pos2(rect.center().x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    if response.has_focus() {
        crate::ui::primitives::paint_focus_ring(painter, rect, 8., t);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::NotAllowed
    })
}

fn centred(
    ui: &Ui,
    label: &str,
    weight: Weight,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut layout = job(label, sans(13., weight), color, 0., 0.);
    layout.wrap.max_width = width.max(1.);
    layout.halign = egui::Align::Center;
    ui.fonts_mut(|f| f.layout_job(layout))
}

/// Buttons sharing the width. Returns the clicked one's key.
pub(super) fn row(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    actions: &[Decision<'_>],
    enabled: bool,
) -> Option<&'static str> {
    if actions.is_empty() {
        return None;
    }
    let width = ui.available_width();
    let each = ((width + GAP) / actions.len() as f32 - GAP).max(1.);
    let k = if enabled { 1. } else { 0.45 };
    let c = &t.c;
    let drawn: Vec<_> = actions
        .iter()
        .map(|a| {
            let (fg, weight) = match a.style {
                Style::Primary => (c.accent_primary, Weight::SemiBold),
                Style::Secondary => (c.text_primary, Weight::Medium),
            };
            let fg = fg.gamma_multiply(k);
            (fg, centred(ui, a.label, weight, fg, each - 16.))
        })
        .collect();
    let height = drawn
        .iter()
        .fold(HEIGHT, |h, (_, g)| h.max(g.size().y + 20.));
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut clicked = None;
    for (index, (action, (fg, galley))) in actions.iter().zip(drawn).enumerate() {
        let rect = Rect::from_min_size(
            area.min + vec2((each + GAP) * index as f32, 0.),
            vec2(each, height),
        );
        let id = id.with(action.key);
        let over = enabled && ui.rect_contains_pointer(rect);
        let (bg, border) = match action.style {
            Style::Primary => (tint(t, if over { 46 } else { 26 }), tint(t, 64)),
            Style::Secondary => (
                if over { c.hover_bg } else { c.hover_bg_subtle },
                if over { c.border_subtle } else { c.divider },
            ),
        };
        let colors = (fg, bg.gamma_multiply(k), border.gamma_multiply(k));
        let response = button(ui, rect, id, action.label, galley, colors, enabled, t);
        let response = if action.help == action.label {
            response
        } else {
            response.on_hover_text(action.help)
        };
        if enabled && response.clicked() {
            clicked = Some(action.key);
        }
    }
    clicked
}

/// The natural width of an outline button: 16px either side of its label.
pub(super) fn outline_width(ui: &Ui, label: &str) -> f32 {
    centred(ui, label, Weight::Medium, Color32::WHITE, f32::INFINITY)
        .size()
        .x
        .ceil()
        + 34.
}

/// `.feedbackBtn`, `.submitBtn`, `.denyBtn`: accent-dim text in an accent
/// outline, at 0.3 opacity when disabled.
pub(super) fn outline(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    id: Id,
    label: &str,
    enabled: bool,
) -> bool {
    let over = enabled && ui.rect_contains_pointer(rect);
    let k = if enabled { 1. } else { 0.3 };
    let fg = if over {
        t.c.accent_primary
    } else {
        t.c.accent_dim
    }
    .gamma_multiply(k);
    let bg = if over {
        tint(t, 20)
    } else {
        Color32::TRANSPARENT
    };
    let galley = centred(ui, label, Weight::Medium, fg, rect.width() - 16.);
    let colors = (fg, bg, tint(t, 64).gamma_multiply(k));
    button(ui, rect, id, label, galley, colors, enabled, t).clicked() && enabled
}

/// `.divider`: small faint caps between two hairlines, 14 above and 12 below.
pub(super) fn divider(ui: &mut Ui, t: &ThemeTokens, label: &str) {
    ui.add_space(14.);
    let mut layout = job(
        &label.to_uppercase(),
        sans(11., Weight::Regular),
        t.c.text_faint,
        0.33,
        17.05,
    );
    layout.wrap.max_width = (ui.available_width() - 40.).max(1.);
    layout.halign = egui::Align::Center;
    let g = ui.fonts_mut(|f| f.layout_job(layout));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    let x = r.center().x;
    let w = g.size().x * 0.5;
    let stroke = Stroke::new(1., t.c.hover_bg);
    ui.painter()
        .hline(r.left()..=x - w - 10., r.center().y, stroke);
    ui.painter()
        .hline((x + w + 10.)..=r.right(), r.center().y, stroke);
    ui.painter().galley(pos2(x, r.top()), g, t.c.text_faint);
    ui.add_space(12.);
}
