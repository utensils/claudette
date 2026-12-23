//! Searchable "+" menu. Keep the filter above the
//! scrolling rows so the keyboard still works in a short, enlarged window.
mod model;

use crate::backend::Command;
use crate::i18n::t as tr;
use crate::state::AppState;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, mono, sans},
};
use crate::ui::{
    icons,
    primitives::{radius, truncated},
};
use crate::views::settings::sections::workspace::hotkeys::{Platform, binding_parts};
use egui::{
    Align, Align2, Frame, Key, Margin, Modifiers, Popup, Rect, Response, ScrollArea, Sense, Stroke,
    TextEdit, Ui, Vec2, pos2, vec2,
};
use model::{Choice, Item};

#[derive(Clone, Default)]
struct Filter {
    text: String,
    active: Option<usize>,
}

fn step(active: Option<usize>, count: usize, down: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (active, down) {
        (None, true) => 0,
        (None, false) => count - 1,
        (Some(i), true) => (i + 1) % count,
        (Some(i), false) => (i + count - 1) % count,
    })
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, button: &Response) {
    let id = Popup::default_response_id(button);
    let state_id = id.with(("filter", ws));
    if button.clicked() {
        ui.data_mut(|d| d.remove::<Filter>(state_id));
        if let Some(repo_id) = s.workspace(ws).map(|w| w.repository_id.clone()) {
            s.send(Command::LoadPinnedPrompts { repo_id });
        }
    }
    let screen = ui.ctx().content_rect().shrink(8.);
    let width = screen.width().clamp(1., 360.);
    let x = button
        .rect
        .left()
        .min(screen.right() - width)
        .max(screen.left());
    let frame = Frame::NONE
        .stroke(Stroke::new(1., t.c.border_subtle))
        .corner_radius(radius(t.radii.xl))
        .shadow(t.shadow_md.to_egui())
        .fill(t.c.surface_overlay);
    let mut run = None;
    let popup = Popup::from_toggle_button_response(button);
    let height = popup.get_expected_size().map_or(0., |size| size.y);
    let y = (button.rect.bottom() + 4.)
        .min(screen.bottom() - height)
        .max(screen.top());
    popup
        .anchor(pos2(x, y))
        .align(egui::RectAlign::BOTTOM_START)
        .align_alternatives(&[])
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width)
        .layout(egui::Layout::top_down(Align::Min))
        .frame(frame)
        .show(|ui| {
            let width = (width - 2.).max(1.);
            ui.set_width(width);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let menu = ui.interact(ui.max_rect(), state_id.with("menu"), Sense::hover());
            menu.widget_info(|| {
                let name = tr("chat", "new_chat_menu_aria");
                egui::WidgetInfo::labeled(egui::Role::Menu, true, name)
            });
            let mut state = ui
                .data(|d| d.get_temp::<Filter>(state_id))
                .unwrap_or_default();
            let (down, up, enter) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                )
            });
            let input = state_id.with("text");
            ui.memory_mut(|m| m.request_focus(input));
            let response = Frame::NONE
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.add_sized(
                        vec2((width - 24.).max(1.), 28.),
                        TextEdit::singleline(&mut state.text)
                            .id(input)
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .align(Align2::LEFT_CENTER)
                            .font(sans(13., Weight::Regular))
                            .text_color(t.c.text_primary)
                            .hint_text(
                                egui::RichText::new(tr("chat", "new_chat_filter_placeholder"))
                                    .color(t.c.text_dim)
                                    .font(sans(13., Weight::Regular)),
                            ),
                    )
                })
                .inner;
            if response.changed() {
                state.active = None;
            }
            divider(ui, t);
            let rows = model::items(s, ws, &state.text);
            if down || up {
                state.active = step(state.active, rows.len(), down);
            }
            if enter {
                run = state
                    .active
                    .or_else(|| model::first(&rows))
                    .and_then(|i| rows.get(i))
                    .map(|v| v.choice.clone());
            }
            let shortcut = binding_parts(
                s.os.keymap.effective_of("global.new-tab"),
                Platform::current() == Platform::Mac,
            )
            .join("");
            let mut scroll = ScrollArea::vertical()
                .id_salt(state_id)
                .max_height((screen.height().min(520.) - 47.).max(48.))
                .auto_shrink([false, true]);
            if response.changed() || button.clicked() {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show(ui, |ui| {
                let mut drawn_agents = false;
                let mut drawn_pins = false;
                let openers = rows.iter().take_while(|r| r.opener()).count();
                let mut strip = None;
                if openers > 0 {
                    let (area, group) = ui.allocate_exact_size(vec2(width, 68.), Sense::hover());
                    group.widget_info(|| {
                        let name = tr("chat", "new_chat_open_group");
                        egui::WidgetInfo::labeled(egui::Role::Group, true, name)
                    });
                    strip = Some(area.shrink(8.));
                    divider(ui, t);
                }
                for (i, item) in rows.iter().enumerate() {
                    let selected = state.active == Some(i);
                    let r = if let Some(strip) = strip
                        && item.opener()
                    {
                        let cell = (strip.width() + 4.) / openers as f32;
                        Rect::from_min_size(
                            strip.min + vec2(i as f32 * cell, 0.),
                            vec2((cell - 4.).max(1.), strip.height()),
                        )
                    } else {
                        if item.agent() && !drawn_agents {
                            heading(ui, t, tr("chat", "new_chat_with"));
                            drawn_agents = true;
                        }
                        if matches!(item.choice, Choice::Pin(_)) && !drawn_pins {
                            if drawn_agents {
                                section_end(ui, t);
                            }
                            heading(ui, t, tr("chat", "new_chat_from_pinned"));
                            drawn_pins = true;
                        }
                        if item.choice == Choice::Settings {
                            if drawn_pins || drawn_agents {
                                section_end(ui, t);
                            }
                            ui.add_space(4.);
                        }
                        ui.allocate_exact_size(
                            vec2(width, if item.agent() { 44. } else { 30. }),
                            Sense::hover(),
                        )
                        .0
                        .shrink2(vec2(4., 0.))
                    };
                    let resp = ui
                        .interact(r, state_id.with(i), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    resp.widget_info(|| {
                        let on = selected;
                        egui::WidgetInfo::selected(egui::Role::Button, true, on, &item.name)
                    });
                    if selected && (down || up) {
                        resp.scroll_to_me(None);
                    }
                    if ui.is_rect_visible(r) {
                        let hot = selected || resp.hovered();
                        if hot {
                            ui.painter()
                                .rect_filled(r, radius(t.radii.md), t.c.hover_bg);
                        }
                        paint(ui, t, r, item, &shortcut, hot);
                        if resp.clicked() {
                            run = Some(item.choice.clone());
                        }
                        if let Some(tip) = &item.tip {
                            resp.on_hover_text(tip);
                        }
                    }
                }
                if rows.is_empty() {
                    let r = ui.allocate_exact_size(vec2(width, 42.), Sense::hover()).0;
                    ui.painter().text(
                        r.left_center() + vec2(12., 0.),
                        Align2::LEFT_CENTER,
                        tr("chat", "new_chat_no_matches"),
                        sans(12., Weight::Regular),
                        t.c.text_dim,
                    );
                }
                ui.add_space(4.);
            });
            ui.data_mut(|d| d.insert_temp(state_id, state));
            if run.is_some() {
                ui.close();
            }
        });
    if let Some(choice) = run {
        choice.run(s, ws);
    }
}

fn divider(ui: &mut Ui, t: &ThemeTokens) {
    let r = ui
        .allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover())
        .0;
    ui.painter().rect_filled(r, 0., t.c.border_subtle);
}

fn section_end(ui: &mut Ui, t: &ThemeTokens) {
    // The section's padding and the next one's margin.
    ui.add_space(8.);
    divider(ui, t);
}

fn heading(ui: &mut Ui, t: &ThemeTokens, label: &str) {
    ui.add_space(4.);
    let r = ui
        .allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover())
        .0;
    ui.painter().text(
        r.left_center() + vec2(12., 0.),
        Align2::LEFT_CENTER,
        label,
        sans(12., Weight::Medium),
        t.c.text_muted,
    );
}

fn paint(ui: &Ui, t: &ThemeTokens, r: Rect, item: &Item, shortcut: &str, hot: bool) {
    let p = ui.painter();
    if item.opener() {
        let fg = if hot {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        icons::paint(
            p,
            Rect::from_center_size(r.center() - vec2(0., 9.), Vec2::splat(16.)),
            item.glyph,
            fg,
        );
        let name = truncated(
            ui,
            &item.name,
            sans(11., Weight::Medium),
            fg,
            (r.width() - 6.).max(1.),
        );
        p.galley(r.center() + vec2(-name.size().x / 2., 3.), name, fg);
        return;
    }
    let mut x = r.left() + 8.;
    let y = r.center().y;
    if item.agent() {
        p.text(
            pos2(x + 8., y),
            Align2::CENTER_CENTER,
            item.name.chars().take(2).collect::<String>(),
            mono(11., Weight::SemiBold),
            t.c.text_muted,
        );
        x += 24.;
    } else if !item.glyph.is_empty() {
        icons::paint(
            p,
            Rect::from_center_size(pos2(x + 8., y), Vec2::splat(14.)),
            item.glyph,
            t.c.text_muted,
        );
        x += 24.;
    }
    let mut room = (r.right() - x - 8.).max(1.);
    let right = match item.choice {
        Choice::Default => shortcut,
        Choice::Pin(_) => &item.detail,
        _ => "",
    };
    if !right.is_empty() {
        let g = truncated(
            ui,
            right,
            mono(11.5, Weight::Regular),
            t.c.text_dim,
            room * 0.45,
        );
        room = (room - g.size().x - 8.).max(1.);
        p.galley(
            pos2(r.right() - 8. - g.size().x, y - g.size().y / 2.),
            g,
            t.c.text_dim,
        );
    }
    let g = truncated(
        ui,
        &item.name,
        sans(13., Weight::Regular),
        t.c.text_primary,
        room,
    );
    p.galley(
        pos2(x, y - g.size().y / 2. - if item.agent() { 8. } else { 0. }),
        g,
        t.c.text_primary,
    );
    if item.agent() {
        let mut description = item.detail.clone();
        if item.choice == Choice::Default {
            if !description.is_empty() {
                description.push_str(" · ");
            }
            description.push_str(tr("chat", "new_chat_default_suffix"));
        }
        let detail = truncated(
            ui,
            &description,
            mono(11.5, Weight::Regular),
            t.c.text_muted,
            room,
        );
        let top = y + 10. - detail.size().y / 2.;
        p.galley(pos2(x, top), detail, t.c.text_muted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backend::BackendGates, state::tests_support::workspace};
    use claudette::{agent_backend::AgentBackendConfig, model::PinnedPrompt};

    fn fixture() -> AppState {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        s.agents.backends = vec![
            AgentBackendConfig::builtin_codex_native(),
            AgentBackendConfig::builtin_anthropic(),
        ];
        s.agents.gates = Some(BackendGates {
            alternative: false,
            codex: true,
            antigravity: false,
        });
        s.settings.insert("default_model".into(), "haiku".into());
        let pin = PinnedPrompt {
            id: 3,
            repo_id: Some("r".into()),
            display_name: "Code review".into(),
            prompt: "Find a terminal fixture".into(),
            auto_send: false,
            plan_mode: None,
            thinking_enabled: None,
            chrome_enabled: None,
            fast_mode: None,
            new_session: true,
            model: None,
            model_provider: None,
            sort_order: 0,
            created_at: String::new(),
        };
        s.pinned_prompts.insert(
            "r".into(),
            vec![
                PinnedPrompt {
                    id: 4,
                    new_session: false,
                    ..pin.clone()
                },
                pin,
            ],
        );
        s
    }

    #[test]
    fn enter_prefers_the_default_then_matching_agents_pins_and_openers() {
        let s = fixture();
        let selected = |q| {
            let rows = model::items(&s, "w", q);
            model::first(&rows).map(|i| rows[i].choice.clone())
        };
        assert_eq!(selected(""), Some(Choice::Default));
        assert_eq!(selected("  HAIKU "), Some(Choice::Default));
        assert!(matches!(
            selected("code"),
            Some(Choice::Default) | Some(Choice::Agent { .. })
        ));
        assert_eq!(selected("terminal"), Some(Choice::Pin(3)));
        assert_eq!(selected("fixture"), Some(Choice::Pin(3)));
        assert_eq!(selected("zz-test-never"), None);
        assert_eq!(step(None, 0, false), None);
        assert_eq!(step(None, 4, false), Some(3));
        assert_eq!(step(Some(3), 4, true), Some(0));
        assert_eq!(step(Some(0), 4, false), Some(3));
    }

    #[test]
    fn alternative_rows_use_the_matching_provider_and_respect_backend_gates() {
        let mut s = fixture();
        let rows = model::items(&s, "w", "codex");
        assert_eq!(rows.len(), 1);
        let choice = rows[0].choice.clone();
        let Choice::Agent { provider, id } = &choice else {
            panic!()
        };
        assert_eq!(provider, &s.agents.backends[0].id);
        assert!(!id.is_empty());
        choice.run(&mut s, "w");
        assert!(matches!(
            s.outbox.pop(),
            Some(Command::CreateSession {
                launch: Some(_),
                ..
            })
        ));
        s.agents.gates.as_mut().unwrap().codex = false;
        assert!(model::items(&s, "w", "codex").is_empty());
    }
}
