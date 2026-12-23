//! Interface › Keyboard shortcuts: search, the
//! shortcut list by category, and the remapper (Rebind captures the next
//! key press, Reset, Disable, Reset all defaults), stored as the desktop
//! app's `keybinding:<id>` settings.

use egui::{Id, Sense, Ui, vec2};

use super::hotkeys::{self, ACTIONS, HotkeyAction, Overrides, Platform};
use super::kit;
use crate::i18n::{t, try_t};
use crate::state::AppState;
use crate::theme::fonts::{Weight, sans};
use crate::views::Cx;
use crate::views::settings::widgets::{self, Row, galley, row};

#[derive(Debug, Default)]
pub struct KeyboardState {
    pub search: String,
    /// The action waiting for a key press.
    pub rebinding: Option<String>,
}

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

fn tx(k: &'static str) -> &'static str {
    try_t("settings", k).unwrap_or(k)
}

/// The categories (in first-seen order) and their matching actions.
pub fn filtered(
    query: &str,
    o: &Overrides,
    p: Platform,
) -> Vec<(&'static str, Vec<&'static HotkeyAction>)> {
    let mac = p == Platform::Mac;
    let mut groups: Vec<(&'static str, Vec<&'static HotkeyAction>)> = Vec::new();
    for a in ACTIONS {
        let parts = hotkeys::binding_parts(hotkeys::effective(a, o, p).as_deref(), mac);
        if !hotkeys::matches_query(
            tx(a.description),
            tx(a.category),
            &hotkeys::search_label(&parts),
            query,
        ) {
            continue;
        }
        match groups.iter_mut().find(|(c, _)| *c == a.category) {
            Some((_, list)) => list.push(a),
            None => groups.push((a.category, vec![a])),
        }
    }
    groups
}

/// `saveBinding`: the binding plus the conflicts it clears.
pub fn save_binding(s: &mut AppState, id: &str, binding: Option<&str>) {
    let o = hotkeys::overrides_from_settings(&s.settings);
    for (action, b) in hotkeys::rebind_updates(id, binding, &o, Platform::current()) {
        s.set_setting(
            &hotkeys::setting_key(&action),
            b.unwrap_or_else(|| "disabled".into()),
        );
    }
    s.settings_ui.workspace.keyboard.rebinding = None;
}

/// `resetAllBindings`.
pub fn reset_all(s: &mut AppState) {
    for a in ACTIONS {
        let key = hotkeys::setting_key(a.id);
        if s.settings.contains_key(&key) {
            s.delete_setting(&key);
        }
    }
    for key in hotkeys::LEGACY_VOICE_KEYS {
        if s.settings.contains_key(key) {
            s.delete_setting(key);
        }
    }
    s.settings_ui.workspace.keyboard.rebinding = None;
}

/// While rebinding: the next key press (from the raw events, so the app's
/// own shortcuts consuming it doesn't hide it).
fn capture(ui: &Ui, a: &HotkeyAction) -> Option<Option<String>> {
    ui.input(|i| {
        for e in &i.raw.events {
            if let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } = e
            {
                if *key == egui::Key::Escape {
                    return Some(None);
                }
                if let Some(b) = hotkeys::capture(
                    a,
                    if a.hold_mode {
                        physical_key.unwrap_or(*key)
                    } else {
                        *key
                    },
                    *modifiers,
                    Platform::current(),
                ) {
                    return Some(Some(b));
                }
            }
        }
        None
    })
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    show_for(ui, s, cx, Platform::current());
}

/// The page with `p`'s bindings and key names.
fn show_for(ui: &mut Ui, s: &mut AppState, cx: &Cx, p: Platform) {
    let t_ = cx.t;
    let mac = p == Platform::Mac;
    let o = hotkeys::overrides_from_settings(&s.settings);

    // Header: title and Reset all defaults.
    let mut reset_everything = false;
    ui.horizontal(|ui| {
        let tw =
            ui.available_width() - kit::icon_btn_width(ui, st("keyboard_reset_all"), false) - 16.0;
        ui.allocate_ui(vec2(tw.max(100.0), 34.0), |ui| {
            widgets::section_title(ui, t_, st("keyboard_title"))
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            reset_everything =
                kit::icon_btn(ui, t_, st("keyboard_reset_all"), None, !o.is_empty(), None)
                    .clicked();
        });
    });
    ui.add_space(32.0);
    if reset_everything {
        reset_all(s);
    }

    let search_id = Id::unique("keyboard-search");
    let w = ui.available_width();
    widgets::text_field(
        ui,
        t_,
        search_id,
        &mut s.settings_ui.workspace.keyboard.search,
        st("keyboard_search_placeholder"),
        w,
    );
    ui.add_space(8.0);

    // Key capture for the action being rebound.
    if let Some(id) = s.settings_ui.workspace.keyboard.rebinding.clone()
        && let Some(a) = hotkeys::find(&id)
    {
        // Hold focus so Settings' own Escape-to-close stays out of the way.
        let cap = Id::unique("keyboard-capture");
        let r = ui.interact(
            egui::Rect::from_min_size(ui.cursor().min, vec2(1.0, 1.0)),
            cap,
            Sense::focusable_noninteractive(),
        );
        r.request_focus();
        let side = s.voice.captured_modifier.take().filter(|_| a.hold_mode);
        match side
            .map(|code| Some(format!("code:{code}")))
            .or_else(|| capture(ui, a))
        {
            Some(None) => s.settings_ui.workspace.keyboard.rebinding = None,
            Some(Some(b)) => save_binding(s, a.id, Some(&b)),
            None => {}
        }
    }

    let groups = filtered(&s.settings_ui.workspace.keyboard.search, &o, p);
    if groups.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            crate::ui::primitives::label(
                ui,
                crate::ui::primitives::text_font(
                    st("keyboard_no_results"),
                    sans(13.0, Weight::Regular),
                    t_.c.text_dim,
                ),
            );
        });
        ui.add_space(24.0);
    }
    let rebinding = s.settings_ui.workspace.keyboard.rebinding.clone();
    let mut start = None;
    let mut cancel = false;
    let mut reset = None;
    let mut disable = None;
    for (category, actions) in &groups {
        ui.add_space(20.0);
        let g = galley(
            ui,
            tx(category),
            sans(14.0, Weight::Medium),
            t_.c.text_primary,
        );
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
        ui.painter().galley(r.min, g, t_.c.text_primary);
        ui.add_space(8.0);
        for a in actions {
            let effective = hotkeys::effective(a, &o, p);
            let custom = o.contains_key(a.id);
            let disabled = effective.is_none();
            let capturing = rebinding.as_deref() == Some(a.id);
            let desc = if disabled {
                Some(st("keyboard_disabled_binding"))
            } else if !a.rebindable {
                Some(st("keyboard_fixed_binding"))
            } else if custom {
                Some(st("keyboard_custom_binding"))
            } else {
                None
            };
            let parts = hotkeys::binding_parts(effective.as_deref(), mac);
            let press = st("keyboard_press_key");
            let caps_w = if capturing {
                galley(ui, press, sans(13.0, Weight::Regular), t_.c.text_primary)
                    .size()
                    .x
            } else {
                parts.iter().map(|p| kit::keycap_width(ui, p)).sum::<f32>()
                    + 4.0 * parts.len().saturating_sub(1) as f32
            }
            .max(80.0);
            let buttons: Vec<&str> = if !a.rebindable {
                Vec::new()
            } else if capturing {
                vec![st("keyboard_cancel")]
            } else {
                vec![
                    st("keyboard_rebind"),
                    st("keyboard_reset"),
                    st("keyboard_disable"),
                ]
            };
            let btn_w: f32 = buttons
                .iter()
                .map(|b| kit::icon_btn_width(ui, b, false) + 8.0)
                .sum();
            // Spelled-out modifiers ("Ctrl+Shift+…") can fill a narrow
            // window: the buttons go under the keys, as they wrap in CSS.
            let wrap = caps_w + btn_w > ui.available_width();
            let (w, h) = if wrap {
                (caps_w.max(btn_w), 76.0)
            } else {
                (caps_w + btn_w, 34.0)
            };
            row(
                ui,
                t_,
                Row::new("", tx(a.description))
                    .desc_opt(desc)
                    .hotkey_row()
                    .control(w, h),
                |ui| {
                    let (all, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                    let badge = egui::Rect::from_min_size(all.min, vec2(caps_w, 34.0));
                    let rest = if wrap {
                        badge.left_bottom() + vec2(0., 8.)
                    } else {
                        badge.right_top() + vec2(8., 0.)
                    };
                    let line = |ui: &mut Ui, r: egui::Rect, gap: f32| {
                        let layout = egui::Layout::left_to_right(egui::Align::Center);
                        let mut ui =
                            ui.new_child(egui::UiBuilder::new().max_rect(r).layout(layout));
                        ui.spacing_mut().item_spacing.x = gap;
                        ui
                    };
                    let mut keys = line(ui, badge, 4.);
                    if capturing {
                        crate::ui::primitives::label(
                            &mut keys,
                            crate::ui::primitives::text_font(
                                press,
                                sans(13.0, Weight::Regular),
                                t_.c.text_primary,
                            ),
                        );
                    } else {
                        for part in &parts {
                            kit::keycap(&mut keys, t_, part);
                        }
                    }
                    let rest = egui::Rect::from_min_size(rest, vec2(btn_w, 34.));
                    let ui = &mut line(ui, rest, 8.);
                    if capturing {
                        cancel |= kit::icon_btn(ui, t_, buttons[0], None, true, None).clicked();
                    } else if a.rebindable {
                        if kit::icon_btn(ui, t_, buttons[0], None, true, None).clicked() {
                            start = Some(a.id);
                        }
                        if kit::icon_btn(ui, t_, buttons[1], None, custom, None).clicked() {
                            reset = Some(a.id);
                        }
                        if kit::icon_btn(ui, t_, buttons[2], None, !disabled, None).clicked() {
                            disable = Some(a.id);
                        }
                    }
                },
            );
        }
        ui.add_space(20.0);
        crate::ui::primitives::divider(ui, t_.c.divider);
    }
    let k = &mut s.settings_ui.workspace.keyboard;
    if cancel {
        k.rebinding = None;
    }
    if let Some(id) = start {
        k.rebinding = Some(id.to_string());
    }
    if let Some(id) = reset {
        s.delete_setting(&hotkeys::setting_key(id));
    }
    if let Some(id) = disable {
        save_binding(s, id, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_groups_by_category_in_catalogue_order() {
        let o = Overrides::new();
        let all = filtered("", &o, Platform::Mac);
        let cats: Vec<&str> = all.iter().map(|(c, _)| *c).collect();
        assert_eq!(
            cats,
            [
                "keyboard_category_navigation",
                "keyboard_category_terminal",
                "keyboard_category_workspace",
                "keyboard_category_editor",
                "keyboard_category_chat",
                "keyboard_category_voice",
                "keyboard_category_help",
            ]
        );
        assert_eq!(
            all.iter().map(|(_, v)| v.len()).sum::<usize>(),
            ACTIONS.len()
        );
        let split = filtered("terminal split", &o, Platform::Mac);
        let ids: Vec<&str> = split
            .iter()
            .flat_map(|(_, v)| v.iter().map(|a| a.id))
            .collect();
        assert_eq!(
            ids,
            [
                "terminal.split-pane-horizontal",
                "terminal.split-pane-vertical"
            ]
        );
        assert!(filtered("no such shortcut zzz", &o, Platform::Mac).is_empty());
    }

    #[test]
    fn long_key_names_leave_the_buttons_inside_a_narrow_page() {
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        for (p, width) in [(Platform::Linux, 380.), (Platform::Windows, 380.)] {
            let mut s = AppState::default();
            let cx = Cx {
                t: &t,
                chrome: crate::ui::panel_header::Chrome {
                    mac_overlay: false,
                    left_sidebar_open: true,
                    zoom: 1.0,
                },
                themes: &themes,
                appearance: &crate::theme::Appearance::default(),
                db_path: std::path::Path::new(""),
                version: "0",
            };
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 6000.),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| show_for(ui, &mut s, &cx, p));
            out.textures_delta.clear();
            let mut disable = 0;
            for shape in &out.shapes {
                if let egui::Shape::Text(x) = &shape.shape {
                    let r = x.galley.rect.translate(x.pos.to_vec2());
                    assert!(r.right() <= width, "{r:?} {}", x.galley.job.text);
                    disable += usize::from(x.galley.job.text == st("keyboard_disable"));
                }
            }
            assert!(disable > 10);
        }
    }

    #[test]
    fn search_hits_the_effective_binding() {
        let mut o = Overrides::new();
        o.insert("global.open-settings".into(), Some("mod+shift+y".into()));
        let hits = filtered("⌘⇧Y", &o, Platform::Mac);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1[0].id, "global.open-settings");
    }

    #[test]
    fn rebinding_writes_keys_and_clears_conflicts() {
        let mut s = AppState::default();
        s.settings_ui.workspace.keyboard.rebinding = Some("global.toggle-sidebar".into());
        save_binding(&mut s, "global.toggle-sidebar", Some("mod+k"));
        assert_eq!(s.settings["keybinding:global.toggle-sidebar"], "mod+k");
        assert_eq!(
            s.settings["keybinding:global.toggle-fuzzy-finder"],
            "disabled"
        );
        assert!(s.settings_ui.workspace.keyboard.rebinding.is_none());
        s.settings
            .insert("voice_hold_hotkey".into(), "AltLeft".into());
        reset_all(&mut s);
        assert!(s.settings.keys().all(|k| !k.starts_with("keybinding:")));
        assert!(!s.settings.contains_key("voice_hold_hotkey"));
    }
}
