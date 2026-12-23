//! System › Plugins:
//! built-in plugins, then Claudette's Lua plugins grouped by kind, each
//! row with a status dot, badge, Details and an enable switch; Details
//! opens the description, required CLIs, grammar extensions and the
//! manifest's settings form. The system speech provider only checks availability here.

mod speech;

use std::collections::{HashMap, HashSet};

use claudette::plugin_runtime::manifest::{PluginKind, PluginSettingField};
use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use serde_json::Value;

use super::{kit, send};
use crate::backend::settings::system::Cmd;
use crate::backend::settings::system::plugins::{BuiltinInfo, PluginInfo};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::views::Cx;
use crate::views::settings::widgets::{self, galley, select_width};

#[derive(Debug, Default)]
pub struct State {
    pub lua: Option<Result<Vec<PluginInfo>, String>>,
    pub builtins: Option<Result<Vec<BuiltinInfo>, String>>,
    pub loading: bool,
    pub error: Option<String>,
    pub reseed_message: Option<String>,
    /// Expanded rows: plugin name, or `builtin:<name>`.
    pub expanded: HashSet<String>,
    pub focus_download: bool,
    /// Text / number field buffers by `plugin\u{0}key`.
    pub bufs: HashMap<String, String>,
}

const KIND_ORDER: [PluginKind; 3] = [
    PluginKind::Scm,
    PluginKind::EnvProvider,
    PluginKind::LanguageGrammar,
];

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

fn kind_label(kind: PluginKind) -> &'static str {
    s_t(match kind {
        PluginKind::Scm => "plugins_kind_scm",
        PluginKind::EnvProvider => "plugins_kind_env_provider",
        PluginKind::LanguageGrammar => "plugins_kind_language_grammar",
    })
}

pub fn reseed_message(warnings: &[String]) -> String {
    if warnings.is_empty() {
        s_t("plugins_reseeded").to_string()
    } else {
        tf(
            "settings",
            "plugins_reseeded_warnings",
            &[
                ("count", &warnings.len()),
                ("warnings", &warnings.join("; ")),
            ],
        )
    }
}

/// `PluginRow`'s dot colour, badge, and whether Details shows.
pub struct RowLook {
    pub cli_issue: bool,
    /// Locale key of the badge.
    pub badge: &'static str,
    pub has_details: bool,
}

pub fn row_look(p: &PluginInfo) -> RowLook {
    let grammar = p.kind == PluginKind::LanguageGrammar;
    let cli_issue = !grammar && !p.cli_available;
    let badge = if !p.enabled {
        "plugins_badge_disabled"
    } else if cli_issue {
        "plugins_badge_cli_missing"
    } else {
        "plugins_badge_loaded"
    };
    RowLook {
        cli_issue,
        badge,
        has_details: !p.settings_schema.is_empty() || cli_issue || !p.extensions.is_empty(),
    }
}

/// Group `plugins` by [`KIND_ORDER`], dropping empty groups.
pub fn grouped(plugins: &[PluginInfo]) -> Vec<(PluginKind, Vec<&PluginInfo>)> {
    KIND_ORDER
        .iter()
        .map(|k| {
            (
                *k,
                plugins.iter().filter(|p| p.kind == *k).collect::<Vec<_>>(),
            )
        })
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

#[derive(Default)]
struct RowOut {
    details: bool,
    toggle: bool,
    select: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Controls {
    Details,
    Switch,
    SelectAndSwitch,
}

/// `.mcpRow`: dot, name, badge, meta on the left; Details + switch right.
#[allow(clippy::too_many_arguments)]
fn mcp_row(
    ui: &mut Ui,
    t: &ThemeTokens,
    dot: egui::Color32,
    name: &str,
    enabled: bool,
    badge: &str,
    meta: Option<&str>,
    details: Option<&str>,
    controls: Controls,
) -> RowOut {
    let mut out = RowOut::default();
    let w = ui.available_width();
    let font = sans(13., Weight::Medium);
    let name_c = if enabled {
        t.c.text_primary
    } else {
        t.c.text_dim
    };
    let name_w = galley(ui, name, font.clone(), name_c).size().x;
    let detail_w = |label: &str| {
        galley(ui, label, sans(11., Weight::Regular), t.c.text_primary)
            .size()
            .x
            + 24.
    };
    let use_label = s_t("plugins_voice_use");
    let actions_w = details.map_or(0., detail_w)
        + match controls {
            Controls::Details => 0.,
            Controls::Switch => 42.,
            Controls::SelectAndSwitch => 42. + detail_w(use_label),
        };
    let job = egui::text::LayoutJob::single_section(
        badge.to_uppercase(),
        egui::text::TextFormat {
            font_id: sans(10., Weight::Regular),
            color: t.c.text_dim,
            extra_letter_spacing: 0.5,
            ..Default::default()
        },
    );
    let badge_g = ui.fonts_mut(|f| f.layout_job(job));
    let badge_w = badge_g.size().x + 10.;
    let meta_w = meta.map_or(0., |m| {
        galley(ui, m, sans(13., Weight::Regular), t.c.text_muted)
            .size()
            .x
            + 6.
    });
    // Reserve the actions before painting the label. A long provider status
    // gets its own line, and even a translated description cannot cover Use.
    let wide = 36. + name_w + badge_w + meta_w + actions_w <= w;
    let separate_actions = !wide && 36. + name_w + actions_w > w;
    let h = 36. + if wide { 0. } else { 20. } + if separate_actions { 26. } else { 0. };
    let (rect, row) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let cy = rect.top() + 18.;
    let x = rect.left() + 22.;
    kit::status_dot(ui, pos2(x - 10., cy), dot);
    let room = (w - 36. - if separate_actions { 0. } else { actions_w }).max(1.);
    let name_g = crate::ui::primitives::truncated(ui, name, font, name_c, room);
    ui.painter()
        .galley(pos2(x, cy - name_g.size().y / 2.), name_g, name_c);
    let bx = if wide { x + name_w + 6. } else { x };
    let by = if wide { cy } else { cy + 21. };
    let badge_room = rect.right() - 8. - bx;
    if badge_w <= badge_room {
        let mx = bx + kit::mcp_badge(ui, t, bx, by, badge_g) + 6.;
        if let Some(m) = meta
            && meta_w + badge_w <= badge_room
        {
            let g = galley(ui, m, sans(13., Weight::Regular), t.c.text_muted);
            ui.painter()
                .galley(pos2(mx, by - g.size().y / 2.), g, t.c.text_muted);
        }
    } else {
        let g = crate::ui::primitives::truncated(
            ui,
            &badge.to_uppercase(),
            sans(10., Weight::Regular),
            t.c.text_dim,
            badge_room,
        );
        let r = Rect::from_min_size(pos2(bx, by - 8.), vec2(badge_room, 16.));
        ui.painter()
            .galley(pos2(bx, by - g.size().y / 2.), g, t.c.text_dim);
        // This region is inside an already allocated row. Allocating again
        // rewinds the layout cursor past a wrapped line of actions.
        ui.interact(r, row.id.with("status"), Sense::hover())
            .on_hover_text(badge);
    }
    let y = if separate_actions {
        rect.bottom() - 18.
    } else {
        cy
    };
    let actions = Rect::from_min_max(
        pos2(rect.left(), y - 10.5),
        pos2(rect.right() - 8., y + 10.5),
    );
    let mut a = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(actions)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    a.spacing_mut().item_spacing.x = 6.0;
    if controls != Controls::Details {
        let aria = &crate::i18n::tf(
            "settings",
            if enabled {
                "plugins_disable_aria"
            } else {
                "plugins_enable_aria"
            },
            &[("name", &name)],
        );
        out.toggle = crate::views::settings::a11y::switch(&mut a, aria, enabled, |ui| {
            crate::ui::primitives::plugin_switch(ui, t, enabled)
        });
    }
    if controls == Controls::SelectAndSwitch {
        out.select = kit::details_btn(&mut a, t, use_label).clicked();
    }
    if let Some(label) = details {
        out.details = kit::details_btn(&mut a, t, label).clicked();
    }
    out
}

fn details_label(expanded: bool) -> &'static str {
    if expanded {
        s_t("plugins_hide_details")
    } else {
        s_t("plugins_details")
    }
}

fn error_row(ui: &mut Ui, t: &ThemeTokens, name: &str, error: &str) {
    let msg = tf("settings", "plugins_group_load_error", &[("error", &error)]);
    mcp_row(
        ui,
        t,
        t.c.status_stopped,
        name,
        true,
        s_t("plugins_badge_error"),
        None,
        None,
        Controls::Details,
    );
    kit::text_block(ui, &msg, 11.0, Weight::Regular, t.c.status_stopped, 16.0);
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, opened: bool) {
    let t_ = cx.t;
    if opened {
        let st = &mut s.settings_ui.system.plugins;
        st.loading = true;
        st.error = None;
        st.reseed_message = None;
        send(s, Cmd::LoadPlugins);
        s.send(crate::backend::Command::Voice(
            crate::backend::voice::VoiceCmd::Status,
        ));
    }
    widgets::section_title(ui, t_, s_t("plugins_title"));
    let st = &s.settings_ui.system.plugins;
    if st.loading && st.lua.is_none() && st.builtins.is_none() {
        kit::description(ui, t_, s_t("plugins_loading"));
        return;
    }
    // The note is an `<em>` after the description.
    let desc = format!("{} ", s_t("plugins_desc"));
    widgets::spans(
        ui,
        t_,
        &[
            (desc.as_str(), widgets::Span::Plain),
            (s_t("plugins_desc_note"), widgets::Span::Italic),
        ],
        t_.c.text_muted,
        20.0,
    );
    if let Some(e) = &st.error {
        let msg = tf("settings", "plugins_action_error", &[("error", e)]);
        kit::text_block(ui, &msg, 11.0, Weight::Regular, t_.c.status_stopped, 16.0);
    }

    let builtins = st.builtins.clone();
    let lua = st.lua.clone();
    match &builtins {
        Some(Err(e)) => kit::field_group(ui, t_, |ui| {
            kit::group_label(ui, t_, s_t("plugins_builtins_label"));
            error_row(ui, t_, s_t("plugins_builtins_label"), e);
        }),
        Some(Ok(list)) if !list.is_empty() => kit::field_group(ui, t_, |ui| {
            kit::group_label(ui, t_, s_t("plugins_builtins_label"));
            for b in list {
                builtin_row(ui, s, t_, b);
            }
        }),
        _ => {}
    }

    speech::providers(ui, s, t_);

    match &lua {
        Some(Err(e)) => kit::field_group(ui, t_, |ui| {
            kit::group_label(ui, t_, s_t("plugins_claudette_label"));
            error_row(ui, t_, s_t("plugins_claudette_label"), e);
        }),
        Some(Ok(list)) => {
            let groups = grouped(list);
            if groups.is_empty() {
                kit::description(ui, t_, s_t("plugins_none"));
            }
            for (kind, items) in groups {
                kit::field_group(ui, t_, |ui| {
                    kit::group_label(ui, t_, kind_label(kind));
                    for p in items {
                        plugin_row(ui, s, t_, p);
                    }
                });
            }
        }
        None => {}
    }

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if kit::icon_btn(ui, t_, None, s_t("plugins_reload"), true).clicked() {
            s.settings_ui.system.plugins.reseed_message = None;
            send(s, Cmd::ReseedPlugins);
        }
        if let Some(m) = &s.settings_ui.system.plugins.reseed_message {
            ui.label(
                egui::RichText::new(m)
                    .font(sans(13.0, Weight::Regular))
                    .color(t_.c.text_muted),
            );
        }
    });
}

fn builtin_row(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, b: &BuiltinInfo) {
    let key = format!("builtin:{}", b.name);
    let expanded = s.settings_ui.system.plugins.expanded.contains(&key);
    let (dot, badge) = if b.enabled {
        (t.c.status_running, s_t("plugins_badge_loaded"))
    } else {
        (t.c.text_faint, s_t("plugins_badge_disabled"))
    };
    let r = mcp_row(
        ui,
        t,
        dot,
        &b.title,
        b.enabled,
        badge,
        None,
        Some(details_label(expanded)),
        Controls::Switch,
    );
    if r.details {
        toggle_expanded(s, key);
    }
    if r.toggle {
        let next = !b.enabled;
        set_local(s, |st| {
            if let Some(Ok(list)) = &mut st.builtins
                && let Some(x) = list.iter_mut().find(|x| x.name == b.name)
            {
                x.enabled = next;
            }
        });
        let k = claudette::agent_mcp::builtin_plugin_setting_key(&b.name);
        local_flag(s, &k, next);
        send(
            s,
            Cmd::SetBuiltinEnabled {
                name: b.name.clone(),
                enabled: next,
            },
        );
    }
    if expanded {
        kit::detail_card(ui, t, |ui| kit::description(ui, t, &b.description));
    }
}

fn set_local(s: &mut AppState, f: impl FnOnce(&mut State)) {
    f(&mut s.settings_ui.system.plugins);
}

/// Mirror a "disabled = `false`, enabled = absent" key in the hydrated map
/// (the backend writes the database).
fn local_flag(s: &mut AppState, key: &str, enabled: bool) {
    if enabled {
        s.settings.remove(key);
    } else {
        s.settings.insert(key.to_string(), "false".into());
    }
}

fn toggle_expanded(s: &mut AppState, key: String) {
    let ex = &mut s.settings_ui.system.plugins.expanded;
    if !ex.remove(&key) {
        ex.insert(key);
    }
}

fn plugin_row(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, p: &PluginInfo) {
    let look = row_look(p);
    let expanded = s.settings_ui.system.plugins.expanded.contains(&p.name);
    let dot = if !p.enabled {
        t.c.text_faint
    } else if look.cli_issue {
        t.c.status_stopped
    } else {
        t.c.status_running
    };
    let meta = format!("v{}", p.version);
    let r = mcp_row(
        ui,
        t,
        dot,
        &p.display_name,
        p.enabled,
        s_t(look.badge),
        Some(&meta),
        look.has_details.then(|| details_label(expanded)),
        Controls::Switch,
    );
    if r.details {
        toggle_expanded(s, p.name.clone());
    }
    if r.toggle {
        let next = !p.enabled;
        set_local(s, |st| {
            if let Some(Ok(list)) = &mut st.lua
                && let Some(x) = list.iter_mut().find(|x| x.name == p.name)
            {
                x.enabled = next;
            }
        });
        local_flag(s, &format!("plugin:{}:enabled", p.name), next);
        send(
            s,
            Cmd::SetPluginEnabled {
                name: p.name.clone(),
                enabled: next,
            },
        );
    }
    if !expanded {
        return;
    }
    kit::detail_card(ui, t, |ui| {
        kit::description(ui, t, &p.description);
        if !p.required_clis.is_empty() {
            let mut line = format!("{} {}", s_t("plugins_requires"), p.required_clis.join(", "));
            if look.cli_issue {
                line.push(' ');
                line.push_str(s_t("plugins_cli_not_found"));
            }
            let color = if look.cli_issue {
                t.c.status_stopped
            } else {
                t.c.text_dim
            };
            kit::text_block(ui, &line, 11.0, Weight::Regular, color, 16.0);
        }
        if !p.extensions.is_empty() {
            kit::hint(
                ui,
                t,
                &format!(
                    "{} {}",
                    s_t("plugins_grammar_extensions"),
                    p.extensions.join(", ")
                ),
            );
        }
        if !p.settings_schema.is_empty() {
            ui.add_space(4.0);
            for field in &p.settings_schema {
                setting_input(ui, s, t, p, field);
                ui.add_space(4.0);
            }
        }
    });
}

fn label_block(ui: &mut Ui, t: &ThemeTokens, label: &str, desc: Option<&str>) {
    kit::text_block(ui, label, 12.0, Weight::Medium, t.c.text_primary, 16.0);
    ui.add_space(2.0);
    if let Some(d) = desc {
        kit::hint(ui, t, d);
    }
}

fn commit(s: &mut AppState, p: &PluginInfo, key: &str, value: Option<Value>) {
    let storage = format!("plugin:{}:setting:{key}", p.name);
    // Shown until the reload lands, so the field does not flash the old value.
    if let Some(Ok(list)) = &mut s.settings_ui.system.plugins.lua
        && let Some(x) = list.iter_mut().find(|x| x.name == p.name)
    {
        let shown = value.clone().unwrap_or(Value::Null);
        x.setting_values.insert(key.to_string(), shown);
    }
    match &value {
        Some(v) if !v.is_null() => {
            s.settings.insert(storage, v.to_string());
        }
        _ => {
            s.settings.remove(&storage);
        }
    }
    send(
        s,
        Cmd::SetPluginSetting {
            name: p.name.clone(),
            key: key.to_string(),
            value,
        },
    );
}

/// The text a number setting shows (`numericValue`).
pub fn number_display(v: &Value) -> String {
    match v {
        // JS `String(n)`: 120.0 → "120".
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::String(s) if s.trim().parse::<f64>().is_ok() => s.clone(),
        _ => String::new(),
    }
}

/// `onChange` for a number field: empty clears, numbers stay numbers, an
/// unparseable entry is kept as a string (the runtime falls back).
pub fn number_value(raw: &str) -> Option<Value> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match raw.parse::<f64>() {
        Ok(n) if n.is_finite() => Some(
            serde_json::Number::from_f64(n)
                .map(|num| {
                    if n.fract() == 0.0 && n.abs() < 1e15 {
                        Value::from(n as i64)
                    } else {
                        Value::Number(num)
                    }
                })
                .unwrap_or(Value::Null),
        ),
        _ => Some(Value::String(raw.to_string())),
    }
}

fn setting_input(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    p: &PluginInfo,
    field: &PluginSettingField,
) {
    let value = p
        .setting_values
        .get(field.key())
        .cloned()
        .unwrap_or(Value::Null);
    let buf_key = format!("{}\u{0}{}", p.name, field.key());
    let id = Id::unique(("plugin-setting", &buf_key));
    match field {
        PluginSettingField::Boolean {
            key,
            label,
            description,
            ..
        } => {
            let on = value == Value::Bool(true);
            let mut flip = false;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                flip = crate::views::settings::a11y::switch(ui, label, on, |ui| {
                    widgets::switch(ui, t, on)
                });
                ui.vertical(|ui| label_block(ui, t, label, description.as_deref()));
            });
            if flip {
                commit(s, p, key, Some(Value::Bool(!on)));
            }
        }
        PluginSettingField::Text {
            key,
            label,
            description,
            default,
            placeholder,
        } => {
            label_block(ui, t, label, description.as_deref());
            let shown = value
                .as_str()
                .map(str::to_string)
                .or_else(|| default.clone())
                .unwrap_or_default();
            let focused = ui.memory(|m| m.has_focus(id));
            let bufs = &mut s.settings_ui.system.plugins.bufs;
            if !focused {
                bufs.insert(buf_key.clone(), shown.clone());
            }
            let buf = bufs.entry(buf_key).or_default();
            let r = widgets::text_field(
                ui,
                t,
                id,
                buf,
                placeholder.as_deref().unwrap_or(""),
                widgets::INPUT_MIN_W,
            );
            // Per keystroke: a section switch never reports the focus loss.
            if r.changed() {
                let v = (!buf.is_empty()).then(|| Value::String(buf.clone()));
                commit(s, p, key, v);
            }
        }
        PluginSettingField::Number {
            key,
            label,
            description,
            default,
            unit,
            ..
        } => {
            label_block(ui, t, label, description.as_deref());
            let shown = number_display(&value);
            let focused = ui.memory(|m| m.has_focus(id));
            let bufs = &mut s.settings_ui.system.plugins.bufs;
            if !focused {
                bufs.insert(buf_key.clone(), shown.clone());
            }
            let buf = bufs.entry(buf_key).or_default();
            let placeholder = default
                .map(|d| number_display(&serde_json::json!(d)))
                .unwrap_or_default();
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                changed = widgets::text_field(ui, t, id, buf, &placeholder, 80.0).changed();
                if let Some(u) = unit {
                    ui.label(
                        egui::RichText::new(u)
                            .font(sans(12.0, Weight::Regular))
                            .color(t.c.text_dim),
                    );
                }
            });
            if changed {
                let v = number_value(buf);
                commit(s, p, key, v);
            }
        }
        PluginSettingField::Select {
            key,
            label,
            description,
            default,
            options,
        } => {
            label_block(ui, t, label, description.as_deref());
            let current = value
                .as_str()
                .map(str::to_string)
                .or_else(|| default.clone())
                .unwrap_or_default();
            let opts: Vec<(&str, &str)> = options
                .iter()
                .map(|o| (o.value.as_str(), o.label.as_str()))
                .collect();
            let labels: Vec<&str> = opts.iter().map(|(_, l)| *l).collect();
            let w = select_width(ui, &labels);
            let (rect, _) = ui.allocate_exact_size(vec2(w, widgets::INPUT_H), Sense::hover());
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            if let Some(v) = widgets::select(&mut child, t, id, &current, &opts, w)
                && v != current
            {
                let v = (!v.is_empty()).then(|| Value::String(v.to_string()));
                commit(s, p, key, v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_setting_is_saved_while_the_field_still_has_focus() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_LIGHT);
        let field: PluginSettingField = serde_json::from_value(serde_json::json!({
            "type": "text", "key": "host", "label": "Host"
        }))
        .unwrap();
        let plugin = PluginInfo {
            name: "demo".into(),
            display_name: "Demo".into(),
            version: "1".into(),
            description: String::new(),
            kind: PluginKind::Scm,
            required_clis: Vec::new(),
            cli_available: true,
            enabled: true,
            settings_schema: vec![field.clone()],
            setting_values: HashMap::new(),
            extensions: Vec::new(),
        };
        let mut s = AppState::default();
        let id = Id::unique(("plugin-setting", &"demo\u{0}host".to_string()));
        for events in [vec![], vec![egui::Event::Text("x".into())]] {
            ctx.memory_mut(|m| m.request_focus(id));
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| {
                setting_input(ui, &mut s, &t, &plugin, &field);
            });
            frame.textures_delta.clear();
        }
        assert_eq!(
            s.settings
                .get("plugin:demo:setting:host")
                .map(String::as_str),
            Some("\"x\"")
        );
    }

    #[test]
    fn truncated_status_keeps_the_third_row_clear_of_the_detail_card() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_LIGHT);
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(263.);
            let top = ui.cursor().top();
            mcp_row(
                ui,
                &t,
                t.c.status_running,
                "Distil-Whisper Large v3",
                true,
                "Selected - Ready for offline transcription (Metal)",
                Some("offline"),
                Some("Hide details"),
                Controls::SelectAndSwitch,
            );
            let h = ui.cursor().top() - top;
            assert!(
                h >= 79.,
                "status tooltip reclaimed the controls row, height {h}"
            );
        });
        frame.textures_delta.clear();
    }
}
