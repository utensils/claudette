//! The composer keeps a single line of prompt buttons and a reachable
//! overflow menu, even when the adjacent sidebars or text size change.
use crate::ui::chrome::ControlHint;
use crate::{
    i18n::tf,
    state::{Action, AppState},
    theme::{
        ThemeTokens,
        fonts::{Type, Weight, mono, sans},
    },
    ui::{
        icons,
        primitives::{radius, truncated},
    },
};
use claudette::model::PinnedPrompt;
use egui::{Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

const MAX_PILLS: usize = 5;

fn fit(widths: &[f32], count: usize, available: f32, more: impl Fn(usize) -> f32) -> usize {
    let mut used = 0.;
    for (i, w) in widths.iter().take(MAX_PILLS).enumerate() {
        let left = count.saturating_sub(i + 1);
        let extra = if left > 0 { 6. + more(left) } else { 0. };
        if used + w + extra > available {
            return i;
        }
        used += w + 6.;
    }
    widths.len().min(MAX_PILLS)
}

/// `MenuSurface`'s roving focus: the arrows wrap, Home and End jump.
fn step(at: usize, total: usize, key: egui::Key) -> usize {
    match key {
        egui::Key::ArrowDown => (at + 1) % total,
        egui::Key::ArrowUp => (at + total - 1) % total,
        egui::Key::End => total - 1,
        _ => 0,
    }
}

fn glyph(prompt: &PinnedPrompt) -> &'static str {
    if prompt.new_session {
        "chat-new"
    } else if prompt.auto_send {
        "send"
    } else {
        "edit"
    }
}

fn tooltip(prompt: &PinnedPrompt) -> String {
    let key = if prompt.new_session {
        "pinned_prompt_tooltip_new_session"
    } else if prompt.auto_send {
        "pinned_prompt_tooltip_auto"
    } else {
        "pinned_prompt_tooltip_insert"
    };
    tf("chat", key, &[("name", &prompt.display_name)])
}

/// `PinnedPromptsBar`: a dim pin glyph, then one 26px pill per prompt
/// (behaviour glyph + name); clicking inserts it (or sends, for auto-send).
pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    row: Rect,
    workspace_id: &str,
    cs: &str,
) {
    let group = ui.interact(row, ui.scope_id().with(("pins-group", cs)), Sense::hover());
    group.widget_info(|| {
        let name = crate::i18n::t("chat", "pinned_prompts_group_aria");
        egui::WidgetInfo::labeled(egui::Role::Group, true, name)
    });
    let p = ui.painter().clone();
    let cy = row.top() + 6.0 + 13.0;
    let mut x = row.left() + 14.0 + 4.0;
    let pin_r = Rect::from_min_size(pos2(x, cy - 7.0), Vec2::splat(14.0));
    icons::paint(&p, pin_r, "pin", t.c.text_dim);
    x += 14.0 + 2.0 + 6.0;
    let font = sans(Type::Caption.size(), Weight::Medium);
    let Some(prompts) = s
        .workspace(workspace_id)
        .and_then(|w| s.pinned_prompts.get(&w.repository_id))
    else {
        return;
    };
    let count = prompts.len();
    let labels: Vec<_> = prompts
        .iter()
        .take(MAX_PILLS)
        .map(|prompt| p.layout_no_wrap(prompt.display_name.clone(), font.clone(), t.c.text_primary))
        .collect();
    let more_font = mono(Type::Caption.size(), Weight::Medium);
    let available = (row.right() - 14. - x).max(1.);
    let widths: Vec<_> = labels.iter().map(|g| g.size().x + 42.).collect();
    let visible = fit(&widths, count, available, |n| {
        p.layout_no_wrap(format!("+{n}"), more_font.clone(), t.c.text_muted)
            .size()
            .x
            + 12.
    });
    let mut used = None;
    for (prompt, g) in prompts.iter().zip(labels).take(visible) {
        let w = g.size().x + 42.;
        let pill = Rect::from_min_size(pos2(x, cy - 13.0), vec2(w, 26.0));
        let resp = ui
            .interact(pill, ui.scope_id().with(("pin", prompt.id)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .control_hint(tooltip(prompt));
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, &prompt.display_name)
        });
        let bg = if resp.hovered() {
            t.c.hover_bg
        } else {
            t.c.hover_bg_subtle
        };
        p.rect(
            pill,
            radius(999.0),
            bg,
            Stroke::new(1.0, t.c.divider),
            StrokeKind::Inside,
        );
        let glyph = glyph(prompt);
        icons::paint(
            &p,
            Rect::from_min_size(pos2(pill.left() + 11.0, cy - 7.0), Vec2::splat(14.0)),
            glyph,
            t.c.text_muted,
        );
        p.galley(
            pos2(pill.left() + 11.0 + 14.0 + 6.0, cy - g.size().y / 2.0),
            g,
            t.c.text_primary,
        );
        if resp.clicked() {
            used = Some(prompt.clone());
        }
        x += w + 6.0;
    }
    if visible < count {
        let total = count - visible;
        let text = format!("+{total}");
        let label = p.layout_no_wrap(text, more_font, t.c.text_muted);
        let w = (label.size().x + 12.).min((row.right() - 14. - x).max(1.));
        let r = Rect::from_min_size(pos2(x, cy - 13.), vec2(w, 26.));
        let more = ui
            .interact(r, ui.scope_id().with(("more-pins", cs)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .control_hint(tf("chat", "pinned_prompts_more_aria", &[("count", &total)]));
        more.widget_info(|| {
            let name = tf("chat", "pinned_prompts_more_aria", &[("count", &total)]);
            egui::WidgetInfo::labeled(egui::Role::Button, true, name)
        });
        if more.hovered()
            || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&more))
        {
            p.rect_filled(r, radius(t.radii.md), t.c.hover_bg);
        }
        p.galley(r.center() - label.size() * 0.5, label, t.c.text_muted);
        egui::Popup::from_toggle_button_response(&more)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .align(egui::RectAlign::TOP_START)
            .gap(4.)
            .show(|ui| {
                let selection = more.id.with("active");
                let mut active = if more.clicked() {
                    0
                } else {
                    ui.data(|d| d.get_temp::<usize>(selection))
                        .unwrap_or(0)
                        .min(total - 1)
                };
                let (next, enter) = ui.input_mut(|i| {
                    use egui::Key::{ArrowDown, ArrowUp, End, Home};
                    let mut pressed = |key| i.consume_key(egui::Modifiers::NONE, key);
                    let key = [ArrowDown, ArrowUp, Home, End]
                        .into_iter()
                        .find(|&k| pressed(k));
                    (
                        key.map(|k| step(active, total, k)),
                        pressed(egui::Key::Enter),
                    )
                });
                let moved = next.is_some();
                if let Some(next) = next {
                    ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    active = next;
                }
                ui.data_mut(|d| d.insert_temp(selection, active));
                let menu_w = (ui.ctx().content_rect().width() - 48.).clamp(80., 240.);
                ui.set_width(menu_w);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                egui::ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() - 48.).clamp(40., 360.))
                    .show(ui, |ui| {
                        for (i, prompt) in prompts[visible..].iter().enumerate() {
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(menu_w, 30.), Sense::click());
                            if i == active && (moved || more.clicked()) {
                                resp.request_focus();
                                resp.scroll_to_me(None);
                            }
                            if resp.hovered() || i == active {
                                ui.painter()
                                    .rect_filled(r, radius(t.radii.md), t.c.hover_bg);
                            }
                            icons::paint(
                                ui.painter(),
                                Rect::from_center_size(
                                    r.left_center() + vec2(16., 0.),
                                    Vec2::splat(14.),
                                ),
                                glyph(prompt),
                                t.c.text_muted,
                            );
                            let g = truncated(
                                ui,
                                &prompt.display_name,
                                sans(13., Weight::Regular),
                                t.c.text_primary,
                                menu_w - 38.,
                            );
                            ui.painter().galley(
                                r.left_center() + vec2(30., -g.size().y / 2.),
                                g,
                                t.c.text_primary,
                            );
                            resp.widget_info(|| {
                                let name = &prompt.display_name;
                                egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                            });
                            if (enter && i == active)
                                || resp.control_hint(tooltip(prompt)).clicked()
                            {
                                used = Some(prompt.clone());
                                ui.close();
                            }
                        }
                    });
            });
    }
    if let Some(prompt) = used {
        s.act(Action::UsePinnedPrompt {
            workspace_id: workspace_id.to_string(),
            chat_session_id: cs.to_string(),
            prompt,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_keys_wrap_and_jump_to_the_ends() {
        use egui::Key::*;
        let at = |i, k| step(i, 3, k);
        assert_eq!((at(2, ArrowDown), at(0, ArrowUp)), (0, 2));
        assert_eq!((at(1, Home), at(0, End)), (0, 2));
    }

    #[test]
    fn all_extra_pins_are_reachable_even_when_the_first_label_is_too_wide() {
        assert_eq!(fit(&[100.; 5], 6, 1000., |_| 30.), 5);
        assert_eq!(fit(&[100.; 5], 6, 241., |_| 30.), 1);
        assert_eq!(fit(&[100.; 5], 6, 242., |_| 30.), 2);
        assert_eq!(fit(&[100.; 2], 2, 206., |_| 30.), 2);
        assert_eq!(fit(&[999., 30.], 2, 140., |_| 30.), 0);
    }
}
