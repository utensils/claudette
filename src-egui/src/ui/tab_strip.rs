//! A clipped tab viewport. Keep the add button outside it, reveal the
//! selected tab on resize and support keyboard, wheel and arrow navigation.
use crate::theme::ThemeTokens;
use egui::{Id, Key, Modifiers, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

pub(crate) const TAB_H: f32 = 34.0;
pub(crate) const TAB_MAX_W: f32 = 240.0;
pub(crate) const PAD_X: f32 = 12.0;
pub(crate) const GAP: f32 = 8.0;
pub(crate) const ICON: f32 = 14.0;
pub(crate) const CLOSE: f32 = 16.0;
/// `.tabBar { gap: 2px }`.
pub(crate) const TAB_GAP: f32 = 2.0;
/// `.addBtn`: 24×24, `margin: 0 0 5px 4px`.
pub(crate) const ADD: f32 = 24.0;
pub(crate) const ADD_INSET: f32 = 8.0;
pub(crate) const ADD_GAP: f32 = TAB_GAP + 4.0;
pub(crate) const ADD_RESERVE: f32 = ADD_GAP + ADD + ADD_INSET;

/// Button placement and viewport sizing must agree, including while the
/// right sidebar is animating or there are enough tabs for scroll arrows.
pub(crate) fn add_button(bar: Rect, last_tab_right: f32, overflows: bool) -> Rect {
    let rightmost = bar.right() - ADD - ADD_INSET;
    let x = if overflows {
        rightmost
    } else {
        (last_tab_right + ADD_GAP).min(rightmost)
    };
    Rect::from_min_size(
        pos2(x.max(bar.left()), bar.bottom() - 5. - ADD),
        Vec2::splat(ADD),
    )
}

/// CSS `flex-shrink: 1` over `flex-basis: auto`: when the items overflow
/// `avail`, each shrinks by its share of the deficit weighted by its *flex
/// base size* (`weights`: the unclamped content width, per the spec), from
/// its hypothetical size (`basis`: content clamped by `max-width`), never
/// below `mins[i]`; items that hit their floor freeze and the rest absorb
/// the remainder.
pub fn flex_shrink(basis: &[f32], weights: &[f32], mins: &[f32], avail: f32) -> Vec<f32> {
    let n = basis.len();
    let mut w = basis.to_vec();
    let mut frozen = vec![false; n];
    for _ in 0..=n {
        let deficit: f32 = w.iter().sum::<f32>() - avail;
        if deficit <= 0.01 {
            break;
        }
        let weight: f32 = (0..n).filter(|&i| !frozen[i]).map(|i| weights[i]).sum();
        if weight <= 0.0 {
            break;
        }
        let mut clamped = false;
        let snapshot = w.clone();
        let flexible: Vec<usize> = (0..n).filter(|&i| !frozen[i]).collect();
        for &i in &flexible {
            let next = snapshot[i] - deficit * weights[i] / weight;
            if next < mins[i] {
                w[i] = mins[i];
                frozen[i] = true;
                clamped = true;
            } else {
                w[i] = next;
            }
        }
        if !clamped {
            break;
        }
        // Undo the provisional shrink of the still-flexible items; the next
        // pass redistributes the remaining deficit among them.
        for i in (0..n).filter(|&i| !frozen[i]) {
            w[i] = snapshot[i];
        }
    }
    w
}

/// The session tab and new-chat control share the same geometry on a paired machine.
pub(crate) fn tab_surface(
    painter: &egui::Painter,
    t: &ThemeTokens,
    rect: Rect,
    active: bool,
    hovered: bool,
) {
    let r = t.radii.md.round() as u8;
    let corner = egui::CornerRadius {
        nw: r,
        ne: r,
        sw: 0,
        se: 0,
    };
    if active {
        // `.active`: `--app-bg` with inset 1px divider top/left/right.
        painter.rect_filled(rect, corner, t.c.app_bg);
        let stroke = Stroke::new(1.0, t.c.divider);
        let rr = t.radii.md;
        painter.vline(rect.left() + 0.5, rect.top() + rr..=rect.bottom(), stroke);
        painter.vline(rect.right() - 0.5, rect.top() + rr..=rect.bottom(), stroke);
        painter.hline(
            rect.left() + rr..=rect.right() - rr,
            rect.top() + 0.5,
            stroke,
        );
        let arc = |c: egui::Pos2, a0: f32| {
            let pts: Vec<egui::Pos2> = (0..=6)
                .map(|k| {
                    let a = a0 + k as f32 / 6.0 * std::f32::consts::FRAC_PI_2;
                    c + vec2(a.cos(), -a.sin()) * (rr - 0.5)
                })
                .collect();
            painter.add(egui::Shape::line(pts, stroke));
        };
        arc(
            pos2(rect.left() + rr, rect.top() + rr),
            std::f32::consts::FRAC_PI_2,
        );
        arc(pos2(rect.right() - rr, rect.top() + rr), 0.0);
    } else if hovered {
        painter.rect_filled(rect, corner, t.c.hover_bg);
    }
}

pub(crate) fn add_control(
    ui: &Ui,
    t: &ThemeTokens,
    painter: &egui::Painter,
    add: Rect,
    id: Id,
) -> egui::Response {
    use crate::ui::{icons, primitives::radius};
    let add_resp = ui
        .interact(add, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&add_resp));
    let (bg, fg) = if add_resp.hovered() || open {
        (t.c.hover_bg, t.c.text_primary)
    } else {
        (egui::Color32::TRANSPARENT, t.c.text_dim)
    };
    painter.rect(
        add,
        radius(t.radii.md),
        bg,
        Stroke::new(1.0, t.c.divider),
        egui::StrokeKind::Inside,
    );
    icons::paint(
        painter,
        Rect::from_center_size(add.center(), Vec2::splat(14.0)),
        "add",
        fg,
    );
    add_resp
}

pub const EDGE: f32 = 19.0;
const MIN_PAGED: f32 = 145.;

#[derive(Default, Clone)]
struct Scroll {
    offset: f32,
    active: Option<Id>,
    viewport: f32,
    active_rect: Option<(f32, f32)>,
}

fn reveal(offset: f32, width: f32, (start, end): (f32, f32)) -> f32 {
    if start < offset || end - start > width {
        start
    } else if end > offset + width {
        end - width
    } else {
        offset
    }
}

fn navigate(key: Key, i: usize, count: usize) -> Option<usize> {
    match key {
        Key::Home => Some(0),
        Key::End => Some(count - 1),
        Key::ArrowLeft => Some((i + count - 1) % count),
        Key::ArrowRight => Some((i + 1) % count),
        _ => None,
    }
}

pub struct Strip {
    pub viewport: Rect,
    pub x: f32,
    pub ids: Vec<Id>,
    pub select: Option<usize>,
    pub active: Option<usize>,
    pub scroll_id: Id,
    pub limit: f32,
}

pub struct Tabs<'a> {
    pub scroll_id: Id,
    pub ids: Vec<Id>,
    pub active: Option<usize>,
    pub widths: &'a [f32],
    pub gap: f32,
    pub height: f32,
    pub reserve: f32,
}

impl Strip {
    pub fn layout(ui: &mut Ui, theme: &ThemeTokens, bar: Rect, tabs: Tabs<'_>) -> Self {
        let Tabs {
            scroll_id,
            ids,
            active,
            widths,
            gap,
            height,
            reserve,
        } = tabs;
        debug_assert_eq!(ids.len(), widths.len());
        let mut scroll = ui
            .data_mut(|d| d.get_temp::<Scroll>(scroll_id))
            .unwrap_or_default();
        let mut viewport = bar;
        viewport.max.x = (bar.right() - reserve).max(bar.left());
        let content = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
        let overflow = content > viewport.width() + 0.1;
        let pages = overflow && viewport.width() >= MIN_PAGED;
        if pages {
            viewport = viewport.shrink2(vec2(EDGE, 0.0));
        }
        let width = viewport.width();
        let limit = (content - width).max(0.0);
        let at = |i: usize| {
            let left = widths[..i].iter().sum::<f32>() + i as f32 * gap;
            (left, left + widths[i])
        };
        let active_id = active.map(|i| ids[i]);
        let rect = active.map(at);
        if let Some(rect) = rect
            && (scroll.active != active_id
                || scroll.viewport != width
                || scroll.active_rect != Some(rect))
        {
            scroll.offset = reveal(scroll.offset, width, rect);
        }
        scroll.active = active_id;
        scroll.active_rect = rect;
        scroll.viewport = width;
        if overflow && ui.rect_contains_pointer(viewport) {
            scroll.offset -= ui.input_mut(|input| {
                let delta = input.smooth_scroll_delta;
                // Let the enclosing settings page scroll at either end.
                if delta.x.abs() <= delta.y.abs()
                    && ((delta.y > 0. && scroll.offset <= 0.)
                        || (delta.y < 0. && scroll.offset >= limit))
                {
                    return 0.;
                }
                input.smooth_scroll_delta = egui::Vec2::ZERO;
                if delta.x.abs() > delta.y.abs() {
                    delta.x
                } else {
                    delta.y
                }
            });
        }

        let mut select = None;
        if let Some(i) = ui
            .memory(|m| m.focused())
            .and_then(|id| ids.iter().position(|tab| *tab == id))
        {
            let key = ui.input_mut(|input| {
                [Key::Home, Key::End, Key::ArrowLeft, Key::ArrowRight]
                    .into_iter()
                    .find(|key| input.consume_key(Modifiers::NONE, *key))
            });
            if let Some(next) = key.and_then(|k| navigate(k, i, ids.len())) {
                select = Some(next);
                scroll.offset = reveal(scroll.offset, width, at(next));
                ui.memory_mut(|m| m.request_focus(ids[next]));
                ui.ctx().request_repaint();
            }
        }
        scroll.offset = scroll.offset.clamp(0.0, limit);
        if pages {
            for right in [false, true] {
                let x = if right { viewport.right() } else { bar.left() };
                let rect = Rect::from_min_size(pos2(x, bar.bottom() - height), vec2(EDGE, height));
                let enabled = if right {
                    scroll.offset < limit - 0.1
                } else {
                    scroll.offset > 0.1
                };
                let response = ui.interact(
                    rect,
                    scroll_id.with(right),
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let hover = enabled && response.hovered();
                if hover {
                    ui.painter()
                        .rect_filled(rect.shrink2(vec2(1.0, 5.0)), 4.0, theme.c.hover_bg);
                }
                let c = rect.center();
                let dx = if right { 1.0 } else { -1.0 };
                let color = if hover {
                    theme.c.text_primary
                } else if enabled {
                    theme.c.text_muted
                } else {
                    theme.c.divider
                };
                ui.painter().add(egui::Shape::line(
                    vec![
                        c + vec2(-2.0 * dx, -4.0),
                        c + vec2(2.0 * dx, 0.0),
                        c + vec2(-2.0 * dx, 4.0),
                    ],
                    Stroke::new(1.4, color),
                ));
                if enabled
                    && response
                        .on_hover_text(crate::i18n::t(
                            "settings",
                            if right {
                                "models_endpoint_tabs_scroll_right"
                            } else {
                                "models_endpoint_tabs_scroll_left"
                            },
                        ))
                        .clicked()
                {
                    // A compact single-tab viewport advances exactly one slot.
                    let step = if widths.iter().all(|w| (w - width).abs() < 0.1) {
                        width + gap
                    } else {
                        (width - 36.).max(32.)
                    };
                    scroll.offset = (scroll.offset + dx * step).clamp(0., limit);
                    ui.ctx().request_repaint();
                }
            }
        }
        let x = viewport.left() - scroll.offset;
        ui.data_mut(|d| d.insert_temp(scroll_id, scroll));
        Self {
            active,
            viewport,
            x,
            ids,
            select,
            scroll_id,
            limit,
        }
    }

    pub fn pan(&self, ui: &mut Ui, delta: f32) {
        let moving = ui.data_mut(|data| {
            let scroll = data.get_temp_mut_or_default::<Scroll>(self.scroll_id);
            let old = scroll.offset;
            scroll.offset = (old + delta).clamp(0.0, self.limit);
            scroll.offset != old
        });
        if moving {
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resizing_keeps_the_selected_tab_inside_the_viewport() {
        let mut offset = 0.0;
        for w in [1200.0, 450.0, 190.0, 155.0, 360.0, 1200.0] {
            offset = reveal(offset, w, (665.0, 817.0)).clamp(0.0, (920.0 - w).max(0.0));
            assert!(offset <= 665.0 && offset + w >= 817.0);
        }
        assert_eq!(offset, 0.0);
    }

    #[test]
    fn keyboard_follows_visible_order_and_wraps() {
        assert_eq!(navigate(Key::ArrowRight, 5, 6), Some(0));
        assert_eq!(navigate(Key::ArrowLeft, 0, 6), Some(5));
        assert_eq!(navigate(Key::Home, 2, 6), Some(0));
        assert_eq!(navigate(Key::End, 2, 6), Some(5));
    }
}
