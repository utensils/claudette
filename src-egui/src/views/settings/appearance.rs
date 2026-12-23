//! Interface › Appearance: follow
//! system, colour theme(s), UI and terminal font sizes, tool-call display,
//! data blocks, running commands, and the interface / monospace fonts.

use egui::{Id, Ui};

use super::registry::{default_bool, default_of, is_key_modified};
use super::widgets::{self, Row, row, select, select_width, switch};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState};
use crate::theme::{ThemeMode, UI_FONT_SIZE_DEFAULT, UI_FONT_SIZE_MAX, UI_FONT_SIZE_MIN};
use crate::views::Cx;

mod font_picker;

pub const TERMINAL_FONT_SIZE_MIN: i64 = 8;
pub const TERMINAL_FONT_SIZE_MAX: i64 = 32;
pub const TERMINAL_FONT_SIZE_DEFAULT: f32 = 11.0;

/// Number-input buffers, resynced from the live
/// value whenever the field isn't being edited.
#[derive(Debug, Default)]
pub struct AppearanceUi {
    pub ui_font: String,
    pub term_font: String,
    picker: font_picker::Picker,
    /// "Custom…" chosen in a font select: the typed family.
    pub custom_sans: Option<String>,
    pub custom_mono: Option<String>,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

fn bool_setting(s: &AppState, key: &str) -> bool {
    match s.settings.get(key) {
        Some(v) => v == "true",
        None => default_bool(key),
    }
}

fn toggle_row(
    ui: &mut Ui,
    cx: &Cx,
    s: &mut AppState,
    id: &str,
    key: &'static str,
    label: &str,
    desc: &str,
) {
    let on = bool_setting(s, key);
    let modified = is_key_modified(key, Some(if on { "true" } else { "false" }));
    let mut flip = false;
    let out = row(
        ui,
        cx.t,
        Row::new(id, label).desc(desc).modified(modified),
        |ui| flip = switch(ui, cx.t, on),
    );
    if out.reset && on != default_bool(key) {
        flip = true;
    }
    if flip {
        s.act(Action::SetSetting {
            key: key.to_string(),
            value: (!on).to_string(),
        });
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    widgets::section_title(ui, t_, s_t("appearance_title"));
    let appearance = cx.appearance;
    let mode = appearance.mode;

    // Follow system.
    let follow = mode == ThemeMode::System;
    let mut toggled = false;
    let out = row(
        ui,
        t_,
        Row::new("color-theme", s_t("appearance_follow_system"))
            .desc(s_t("appearance_follow_system_desc"))
            .modified(is_key_modified("theme_mode", Some(mode.as_str()))),
        |ui| {
            let name = s_t("appearance_follow_system_aria");
            toggled =
                crate::views::settings::a11y::switch(ui, name, follow, |ui| switch(ui, t_, follow))
        },
    );
    if toggled {
        let next = if follow {
            if ui.ctx().system_theme() == Some(egui::Theme::Light) {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            }
        } else {
            ThemeMode::System
        };
        s.act(Action::SetThemeMode(next));
    }
    if out.reset {
        s.act(Action::SetThemeMode(ThemeMode::Dark));
    }

    // Colour theme(s): every theme is offered in each slot.
    let choices = cx.themes.choices();
    let options: Vec<(&str, &str)> = choices
        .iter()
        .map(|c| (c.id.as_str(), c.name.as_str()))
        .collect();
    let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
    let width = select_width(ui, &labels);
    let slots: Vec<(bool, &'static str, &'static str, &'static str)> = match mode {
        ThemeMode::Dark => vec![(true, "dark-theme", "appearance_color_theme", "theme_dark")],
        ThemeMode::Light => vec![(
            false,
            "light-theme",
            "appearance_color_theme",
            "theme_light",
        )],
        ThemeMode::System => vec![
            (true, "dark-theme", "appearance_dark_theme", "theme_dark"),
            (
                false,
                "light-theme",
                "appearance_light_theme",
                "theme_light",
            ),
        ],
    };
    for (i, (dark, id, label_key, key)) in slots.into_iter().enumerate() {
        let current = if dark {
            &appearance.dark_id
        } else {
            &appearance.light_id
        };
        // In system mode only the first row carries the hint.
        let desc = (i == 0).then(|| s_t("appearance_color_theme_desc"));
        let mut picked = None;
        let out = row(
            ui,
            t_,
            Row::new(id, s_t(label_key))
                .desc_opt(desc)
                .modified(is_key_modified(key, Some(current)))
                .control(width, widgets::INPUT_H),
            |ui| {
                picked = select(
                    ui,
                    t_,
                    Id::unique(("theme-select", id)),
                    current,
                    &options,
                    width,
                )
            },
        );
        if let Some(theme) = picked {
            s.act(Action::SetThemeSlot {
                dark,
                id: theme.to_string(),
            });
        }
        if out.reset {
            s.act(Action::SetThemeSlot {
                dark,
                id: default_of(key).to_string(),
            });
        }
    }

    // UI font size.
    let size = appearance.ui_font_size.round() as i64;
    let ui_id = Id::unique("settings-ui-font-size");
    if !ui.memory(|m| m.has_focus(ui_id)) {
        s.settings_ui.appearance.ui_font = size.to_string();
    }
    let desc_key = if cfg!(target_os = "macos") {
        "appearance_ui_font_size_desc_mac"
    } else {
        "appearance_ui_font_size_desc_other"
    };
    let desc = tf(
        "settings",
        desc_key,
        &[
            ("min", &UI_FONT_SIZE_MIN),
            ("max", &UI_FONT_SIZE_MAX),
            ("default", &UI_FONT_SIZE_DEFAULT),
        ],
    );
    let mut committed = None;
    let out = row(
        ui,
        t_,
        Row::new("ui-font-size", s_t("appearance_ui_font_size"))
            .desc(&desc)
            .modified(is_key_modified("ui_font_size", Some(&size.to_string())))
            .control(80.0, widgets::INPUT_H),
        |ui| {
            committed = widgets::number_input(
                ui,
                t_,
                ui_id,
                &mut s.settings_ui.appearance.ui_font,
                UI_FONT_SIZE_MIN as i64,
                UI_FONT_SIZE_MAX as i64,
            )
        },
    );
    if let Some(v) = committed
        && v != size
    {
        s.act(Action::SetUiFontSize(v as f32));
    }
    if out.reset {
        s.act(Action::SetUiFontSize(UI_FONT_SIZE_DEFAULT));
    }

    // Terminal font size.
    let term = s.terminals.font_size().round() as i64;
    let term_id = Id::unique("settings-terminal-font-size");
    if !ui.memory(|m| m.has_focus(term_id)) {
        s.settings_ui.appearance.term_font = term.to_string();
    }
    let mut committed = None;
    let out = row(
        ui,
        t_,
        Row::new("terminal-font-size", s_t("appearance_terminal_font_size"))
            .desc(s_t("appearance_terminal_font_size_desc"))
            .modified(is_key_modified(
                "terminal_font_size",
                Some(&term.to_string()),
            ))
            .control(80.0, widgets::INPUT_H),
        |ui| {
            committed = widgets::number_input(
                ui,
                t_,
                term_id,
                &mut s.settings_ui.appearance.term_font,
                TERMINAL_FONT_SIZE_MIN,
                TERMINAL_FONT_SIZE_MAX,
            )
        },
    );
    use crate::terminal::TermAction;
    if let Some(v) = committed
        && v != term
    {
        s.act(Action::Terminal(TermAction::SetFontSize(v as f32)));
    }
    if out.reset {
        s.act(Action::Terminal(TermAction::SetFontSize(
            TERMINAL_FONT_SIZE_DEFAULT,
        )));
    }

    // Group adjacent tool calls (`tool_display_mode`: grouped / inline).
    let grouped = s
        .settings
        .get("tool_display_mode")
        .is_none_or(|v| v != "inline");
    let mut flip = false;
    let out = row(
        ui,
        t_,
        Row::new("group-tool-calls", s_t("appearance_group_tool_calls"))
            .desc(s_t("appearance_group_tool_calls_desc"))
            .modified(!grouped),
        |ui| flip = switch(ui, t_, grouped),
    );
    if flip || (out.reset && !grouped) {
        s.act(Action::SetSetting {
            key: "tool_display_mode".into(),
            value: if grouped { "inline" } else { "grouped" }.into(),
        });
    }

    toggle_row(
        ui,
        cx,
        s,
        "extended-tool-output",
        "extended_tool_call_output",
        s_t("appearance_extended_tool_call_output"),
        s_t("appearance_extended_tool_call_output_desc"),
    );
    toggle_row(
        ui,
        cx,
        s,
        "rich-blocks",
        "rich_blocks_enabled",
        s_t("appearance_rich_blocks"),
        s_t("appearance_rich_blocks_desc"),
    );
    toggle_row(
        ui,
        cx,
        s,
        "sidebar-running-commands",
        "show_sidebar_running_commands",
        s_t("appearance_show_running_commands"),
        s_t("appearance_show_running_commands_desc"),
    );

    font_row(ui, s, cx, false);
    font_row(ui, s, cx, true);
}

/// Interface and monospace use the same searchable system catalog and
/// allow custom names even when a platform cannot enumerate its fonts.
fn font_row(ui: &mut Ui, s: &mut AppState, cx: &Cx, mono: bool) {
    let t_ = cx.t;
    let (id, key, label, desc, custom_label, custom_desc, placeholder) = if mono {
        (
            "monospace-font",
            "font_family_mono",
            "appearance_monospace_font",
            "appearance_monospace_font_desc",
            "appearance_custom_monospace_font",
            "appearance_custom_monospace_font_desc",
            "appearance_monospace_font_placeholder",
        )
    } else {
        (
            "interface-font",
            "font_family_sans",
            "appearance_interface_font",
            "appearance_interface_font_desc",
            "appearance_custom_interface_font",
            "appearance_custom_interface_font_desc",
            "appearance_interface_font_placeholder",
        )
    };
    let stored = s.settings.get(key).cloned().unwrap_or_default();
    let catalog = crate::theme::system_fonts::catalog::families(ui.ctx());
    let families = catalog.unwrap_or_default();
    let unknown =
        !stored.is_empty() && catalog.is_some() && !families.iter().any(|f| f.name == stored);
    let custom_state = custom_slot(s, mono);
    if unknown && custom_state.is_none() {
        *custom_state = Some(stored.clone());
    }
    let custom = custom_state.is_some();
    let bundled = if mono { "JetBrains Mono" } else { "Inter" };
    let choice = font_picker::Selection {
        column_left: ui.available_rect_before_wrap().left(),
        id: Id::unique(("font-select", key)),
        mono,
        value: &stored,
        custom,
        families,
        default: tf("modals", "font_default", &[("font", &bundled)]),
    };
    let width = choice.width(ui);
    let mut picked = None;
    let out = row(
        ui,
        t_,
        Row::new(id, s_t(label))
            .desc(s_t(desc))
            .modified(is_key_modified(key, Some(&stored)))
            .control(width, if mono { 27. } else { 26. }),
        |ui| {
            picked = s.settings_ui.appearance.picker.show(ui, t_, choice, width);
        },
    );
    if out.reset {
        picked = Some(font_picker::Pick::Set(String::new()));
    }
    match picked {
        Some(font_picker::Pick::Custom) => *custom_slot(s, mono) = Some(stored.clone()),
        Some(font_picker::Pick::Set(value)) => {
            *custom_slot(s, mono) = None;
            s.act(Action::SetSetting {
                key: key.into(),
                value,
            });
        }
        None => {}
    }
    if let Some(hint) = font_hint(
        &stored,
        &crate::theme::system_fonts::status(ui.ctx(), mono),
        mono,
    ) {
        widgets::paragraph(ui, t_, &hint, t_.c.text_dim);
        ui.add_space(6.0);
    }
    if let Some(buf) = custom_slot(s, mono).as_mut() {
        let mut commit = None;
        row(
            ui,
            t_,
            Row::new("", s_t(custom_label))
                .desc(s_t(custom_desc))
                .control(widgets::INPUT_MIN_W, widgets::INPUT_H),
            |ui| {
                let r = widgets::text_field(
                    ui,
                    t_,
                    Id::unique(("font-custom", key)),
                    buf,
                    s_t(placeholder),
                    widgets::INPUT_MIN_W,
                );
                if r.lost_focus() && !buf.trim().is_empty() {
                    commit = Some(buf.trim().to_string());
                }
            },
        );
        if let Some(v) = commit {
            s.act(Action::SetSetting {
                key: key.into(),
                value: v,
            });
        }
    }
}

/// The line under a font row while a custom family loads or when it is not
/// installed (the bundled face is used then).
fn font_hint(
    stored: &str,
    status: &crate::theme::system_fonts::FontStatus,
    mono: bool,
) -> Option<String> {
    use crate::theme::system_fonts::FontStatus;
    let bundled = if mono { "JetBrains Mono" } else { "Inter" };
    match status {
        _ if stored.trim().is_empty() => None,
        FontStatus::Loading => Some(format!("Loading “{}”…", stored.trim())),
        FontStatus::Missing => Some(format!(
            "“{}” isn't installed on this system, so the bundled {bundled} is used.",
            stored.trim()
        )),
        FontStatus::Default | FontStatus::Loaded(_) => None,
    }
}

fn custom_slot(s: &mut AppState, mono: bool) -> &mut Option<String> {
    if mono {
        &mut s.settings_ui.appearance.custom_mono
    } else {
        &mut s.settings_ui.appearance.custom_sans
    }
}

#[cfg(test)]
mod tests {
    use super::font_hint;
    use crate::theme::system_fonts::FontStatus;

    #[test]
    fn font_hint_only_speaks_up_for_a_custom_family() {
        assert_eq!(font_hint("", &FontStatus::Missing, false), None);
        assert_eq!(
            font_hint("Fira", &FontStatus::Loaded("/f".into()), true),
            None
        );
        assert!(
            font_hint("Fira", &FontStatus::Loading, true)
                .unwrap()
                .contains("Loading")
        );
        let missing = font_hint(" Fira ", &FontStatus::Missing, true).unwrap();
        assert!(missing.contains("“Fira”") && missing.contains("JetBrains Mono"));
        assert!(
            font_hint("Fira", &FontStatus::Missing, false)
                .unwrap()
                .contains("Inter")
        );
    }
}
