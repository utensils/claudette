//! The per-repository environment-providers panel: one row per env-provider plugin (direnv, mise,
//! dotenv, nix-devshell, third-party) with its status, var count, enable
//! switch, error details, and the per-repo settings drawer; Reload evicts
//! the cache and re-resolves. Repository pages call [`show`]; it loads
//! itself on first draw.
use crate::backend::settings::workspace::providers::{Action, Request, Target};
use std::collections::{HashMap, HashSet};

use egui::{Color32, Id, Rect, Sense, Stroke, Ui, vec2};

use super::{Cmd, kit, send};
use crate::backend::settings::workspace::{EnvPluginInfo, EnvSourceInfo, Update};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;
use crate::views::Cx;
use crate::views::settings::widgets::{self, BODY_LINE};
use claudette::plugin_runtime::manifest::PluginSettingField;

/// Every repository's panel, by repo id.
pub type EnvPanels = HashMap<String, EnvPanelState>;

#[derive(Debug, Default)]
pub struct EnvPanelState {
    pub requested: bool,
    pub loading: bool,
    pub sources: Option<Vec<EnvSourceInfo>>,
    pub fetch_error: Option<String>,
    pub expanded: HashSet<String>,
    pub plugins: HashMap<String, EnvPluginInfo>,
    pub overrides: HashMap<String, HashMap<String, serde_json::Value>>,
    pub overrides_loaded: HashSet<String>,
    /// Text / number field buffers, by `plugin\0key`.
    pub buffers: HashMap<String, String>,
    pub copied: Option<(String, f64)>,
}

/// `envProviderCategoryColor`: bundled providers keep slots A–D, others
/// hash (FNV-1a over UTF-16 units) into E–H. Returns the slot letter.
pub fn category_slot(plugin: &str) -> char {
    match plugin {
        "env-direnv" => 'a',
        "env-mise" => 'b',
        "env-nix-devshell" => 'c',
        "env-dotenv" => 'd',
        _ => {
            let mut h: u32 = 0x811c_9dc5;
            for unit in plugin.encode_utf16() {
                h ^= u32::from(unit);
                h = h.wrapping_mul(0x0100_0193);
            }
            ['e', 'f', 'g', 'h'][(h % 4) as usize]
        }
    }
}

pub fn category_color(t_: &ThemeTokens, plugin: &str) -> Color32 {
    let c = &t_.c;
    match category_slot(plugin) {
        'a' => c.category_a_fg,
        'b' => c.category_b_fg,
        'c' => c.category_c_fg,
        'd' => c.category_d_fg,
        'e' => c.category_e_fg,
        'f' => c.category_f_fg,
        'g' => c.category_g_fg,
        _ => c.category_h_fg,
    }
}

/// `stateBadge`'s key.
pub fn state_badge_key(s: &EnvSourceInfo) -> &'static str {
    if s.unavailable {
        "env_panel_state_not_installed"
    } else if !s.enabled {
        "env_panel_state_disabled"
    } else if code_blocked(s) {
        "env_panel_state_code_blocked"
    } else if s.error.is_some() {
        "env_panel_state_error"
    } else if !s.detected {
        "env_panel_state_not_detected"
    } else if s.cached {
        "env_panel_state_cached"
    } else {
        "env_panel_state_fresh"
    }
}

/// A provider the untrusted-code gate skipped: not a failure.
fn code_blocked(s: &EnvSourceInfo) -> bool {
    s.error.as_deref() == Some(claudette::code_trust::SOURCE_BLOCKED)
}

fn state_color(t_: &ThemeTokens, s: &EnvSourceInfo) -> Color32 {
    if s.unavailable || !s.enabled || code_blocked(s) || (s.error.is_none() && !s.detected) {
        t_.c.text_faint
    } else if s.error.is_some() {
        t_.c.status_stopped
    } else if s.cached {
        t_.c.status_idle
    } else {
        t_.c.status_running
    }
}

/// `unavailableTooltip`.
pub fn unavailable_tooltip(plugin: &str) -> String {
    let tool = match plugin {
        "env-nix-devshell" => "nix",
        "env-mise" => "mise",
        "env-direnv" => "direnv",
        _ => {
            let hint = t("settings", "env_panel_restart_hint");
            return tf(
                "settings",
                "env_panel_cli_missing_tooltip",
                &[("hint", &hint)],
            );
        }
    };
    tf(
        "settings",
        "env_panel_install_tool_tooltip",
        &[("tool", &tool)],
    )
}

/// `formatRelativeTime`.
pub fn relative_time(ms: u128, now: u128) -> String {
    if ms == 0 {
        return String::new();
    }
    let diff = now.saturating_sub(ms);
    let n = |d: u128| (diff / d) as u64;
    if diff < 5_000 {
        t("settings", "env_panel_time_just_now").to_string()
    } else if diff < 60_000 {
        tf(
            "settings",
            "env_panel_time_seconds_ago",
            &[("count", &n(1000))],
        )
    } else if diff < 3_600_000 {
        tf(
            "settings",
            "env_panel_time_minutes_ago",
            &[("count", &n(60_000))],
        )
    } else if diff < 86_400_000 {
        tf(
            "settings",
            "env_panel_time_hours_ago",
            &[("count", &n(3_600_000))],
        )
    } else {
        use chrono::TimeZone;
        chrono::Local
            .timestamp_millis_opt(ms as i64)
            .single()
            .map(|d| d.format("%-m/%-d/%Y").to_string())
            .unwrap_or_default()
    }
}

/// Placeholder rows: every globally enabled provider, with the repo's
/// persisted enable state, before the resolve returns.
pub fn placeholder_rows(plugins: &[EnvPluginInfo], disabled: &[String]) -> Vec<EnvSourceInfo> {
    plugins
        .iter()
        .filter(|p| p.enabled)
        .map(|p| EnvSourceInfo {
            plugin_name: p.name.clone(),
            display_name: p.display_name.clone(),
            detected: false,
            enabled: !disabled.contains(&p.name),
            unavailable: false,
            vars_contributed: 0,
            cached: false,
            evaluated_at_ms: 0,
            error: None,
        })
        .collect()
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let panels = &mut s.settings_ui.workspace.env;
    match u {
        Update::EnvPlaceholders {
            repo_id,
            plugins,
            disabled,
        } => {
            let p = panels.entry(repo_id).or_default();
            if p.sources.is_none() {
                p.sources = Some(placeholder_rows(&plugins, &disabled));
            }
            p.plugins = plugins.into_iter().map(|i| (i.name.clone(), i)).collect();
        }
        Update::EnvSources { repo_id, result } => {
            let p = panels.entry(repo_id).or_default();
            p.loading = false;
            match result {
                Ok(rows) => {
                    p.fetch_error = None;
                    p.sources = Some(rows);
                }
                Err(e) => p.fetch_error = Some(e),
            }
        }
        Update::EnvToggleFailed {
            repo_id,
            plugin,
            enabled,
        } => {
            let p = panels.entry(repo_id).or_default();
            p.loading = false;
            if let Some(row) = p
                .sources
                .iter_mut()
                .flatten()
                .find(|r| r.plugin_name == plugin)
            {
                row.enabled = enabled;
            }
        }
        Update::EnvOverrides {
            repo_id,
            plugin,
            values,
        } => {
            let p = panels.entry(repo_id).or_default();
            p.overrides_loaded.insert(plugin.clone());
            p.overrides.insert(plugin, values);
        }
        Update::EnvError { repo_id, error } => {
            let p = panels.entry(repo_id).or_default();
            p.loading = false;
            p.fetch_error = Some(error);
        }
        _ => {}
    }
}

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Draw the panel for `repo_id` (loads on first draw). Called from the
/// repository settings page (`sections/agents`, `repo:<id>`).
pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo_id: &str) {
    let t_ = cx.t;
    let panel = s
        .settings_ui
        .workspace
        .env
        .entry(repo_id.to_string())
        .or_default();
    if !panel.requested {
        panel.requested = true;
        panel.loading = true;
        send(
            s,
            Cmd::EnvPlaceholders {
                repo_id: repo_id.into(),
            },
        );
        send(
            s,
            Cmd::Environment(Request::new(Target::checkout(repo_id), Action::Inspect)),
        );
    }
    let panel = s
        .settings_ui
        .workspace
        .env
        .entry(repo_id.to_string())
        .or_default();
    if let Some(e) = &panel.fetch_error {
        kit::hint(
            ui,
            &tf("settings", "env_panel_load_failed", &[("error", e)]),
            12.0,
            t_.c.status_stopped,
        );
        if kit::small_btn(ui, t_, st("env_panel_reload")).clicked() {
            send(
                s,
                Cmd::Environment(Request::new(
                    Target::checkout(repo_id),
                    Action::Reload(None),
                )),
            );
        }
        return;
    }
    let muted = t_.c.text_muted;
    let Some(sources) = panel.sources.clone() else {
        kit::hint(ui, st("env_panel_loading"), 13.0, muted);
        return;
    };
    if sources.is_empty() {
        kit::hint(ui, st("env_panel_none_installed"), 13.0, muted);
        return;
    }
    let desc = tf(
        "settings",
        "env_panel_description",
        &[("kind", &st("env_panel_kind_repo"))],
    );
    widgets::spans(ui, t_, &widgets::code_spans(&desc), muted, 13.0 * BODY_LINE);
    ui.add_space(8.0);
    if let Some(hint) = s.environment.hint(&format!("repo:{repo_id}")) {
        kit::hint(ui, &hint, 12., t_.c.text_muted);
        ui.add_space(8.);
    }

    let mut cmds = Vec::new();
    let mut resolve = None;
    let now = now_ms();
    for src in &sources {
        if source_row(ui, t_, panel, repo_id, src, now, &mut cmds) {
            resolve = Some(src);
        }
        ui.add_space(2.0);
    }
    ui.add_space(8.0);
    let loading = panel.loading;
    let label = if loading {
        st("env_panel_reloading")
    } else {
        st("env_panel_reload")
    };
    if kit::icon_btn(ui, t_, label, None, !loading, None).clicked() {
        panel.loading = true;
        cmds.push(Cmd::Environment(Request::new(
            Target::checkout(repo_id),
            Action::Reload(None),
        )));
    }
    if let Some(src) = resolve {
        crate::env_state::resolve_prompt(s, repo_id, src);
    }
    for c in cmds {
        send(s, c);
    }
}

fn source_row(
    ui: &mut Ui,
    t_: &ThemeTokens,
    p: &mut EnvPanelState,
    repo_id: &str,
    src: &EnvSourceInfo,
    now: u128,
    cmds: &mut Vec<Cmd>,
) -> bool {
    let mut resolve = false;
    let name = src.plugin_name.as_str();
    let has_error = src.enabled
        && !src.unavailable
        && src.error.is_some()
        && src.error.as_deref() != Some("disabled")
        && !code_blocked(src);
    let info = p.plugins.get(name).cloned();
    let show_settings = info
        .as_ref()
        .is_some_and(|i| i.enabled && !i.settings_schema.is_empty());
    let open = p.expanded.contains(name);
    let toggle_on = src.enabled && !src.unavailable;
    let mut flip = false;
    let mut expand = false;

    let badge = st(state_badge_key(src));
    let expandable = (show_settings || has_error).then(|| {
        if open {
            st("env_panel_hide")
        } else if show_settings {
            st("env_panel_settings")
        } else {
            st("env_panel_details")
        }
    });
    let prompt = crate::env_state::trust_error(src).map(|_| st("env_panel_resolve"));
    let controls = 36.
        + [expandable, prompt]
            .into_iter()
            .flatten()
            .map(|label| {
                ui.painter()
                    .layout_no_wrap(label.into(), sans(11., Weight::Regular), t_.c.text_primary)
                    .size()
                    .x
                    + 24.
            })
            .sum::<f32>();
    let bg = ui.painter().add(egui::Shape::Noop);
    let row = egui::Frame::NONE
        .inner_margin(egui::Margin {
            top: 6,
            bottom: 6,
            left: 11,
            right: 8,
        })
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            ui.spacing_mut().interact_size.y = 20.;
            ui.spacing_mut().item_spacing = vec2(6., 4.);
            ui.horizontal_wrapped(|ui| {
                let (dot, dot_resp) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter()
                    .circle_filled(dot.center(), 4.0, state_color(t_, src));
                dot_resp.on_hover_text(badge);
                let nc = if toggle_on {
                    t_.c.text_primary
                } else {
                    t_.c.text_faint
                };
                ui.add(
                    egui::Label::new(crate::ui::primitives::text_font(
                        &src.display_name,
                        sans(13., Weight::Medium),
                        nc,
                    ))
                    .truncate(),
                )
                .on_hover_text(&src.display_name);
                let b = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(5, 1))
                    .fill(t_.c.selected_bg)
                    .corner_radius(3.)
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(badge.to_uppercase())
                                .font(sans(10., Weight::Regular))
                                .extra_letter_spacing(0.5)
                                .line_height(Some(15.5))
                                .color(t_.c.text_dim),
                        )
                    });
                if src.unavailable {
                    b.inner.on_hover_text(unavailable_tooltip(name));
                }
                if toggle_on && src.detected && src.error.is_none() {
                    let mut line = tf(
                        "settings",
                        "env_panel_vars",
                        &[("count", &src.vars_contributed)],
                    );
                    if src.evaluated_at_ms > 0 {
                        line = format!("{line} · {}", relative_time(src.evaluated_at_ms, now));
                    }
                    ui.label(crate::ui::primitives::text_font(
                        line,
                        sans(13., Weight::Regular),
                        t_.c.text_dim,
                    ));
                }
                // Reserve the whole action group when it fits. Otherwise the group
                // starts a new line instead of painting over the provider status.
                let remaining = ui.available_size_before_wrap().x;
                let slot = if remaining >= controls {
                    remaining
                } else {
                    width
                };
                ui.allocate_ui_with_layout(
                    vec2(slot, 20.),
                    egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                    |ui| {
                        let toggle = ui.add_enabled_ui(!src.unavailable, |ui| {
                            crate::ui::primitives::plugin_switch(ui, t_, toggle_on)
                        });
                        flip = toggle.inner;
                        if src.unavailable {
                            toggle
                                .response
                                .on_disabled_hover_text(unavailable_tooltip(name));
                        } else {
                            let key = if toggle_on {
                                "env_panel_toggle_disable"
                            } else {
                                "env_panel_toggle_enable"
                            };
                            toggle.response.on_hover_text(tf(
                                "settings",
                                key,
                                &[("name", &src.display_name)],
                            ));
                        }
                        if let Some(label) = expandable {
                            expand = kit::small_btn(ui, t_, label).clicked();
                        }
                        if let Some(label) = prompt {
                            resolve = kit::small_btn(ui, t_, label)
                                .on_hover_text(st("env_panel_resolve_tooltip"))
                                .clicked();
                        }
                    },
                );
            });
        })
        .response
        .rect;
    if ui.rect_contains_pointer(row) {
        ui.painter()
            .set(bg, egui::Shape::rect_filled(row, 4., t_.c.hover_bg));
    }
    let bar = Rect::from_min_size(row.min, vec2(3., row.height()));
    ui.painter().rect_filled(bar, 0., category_color(t_, name));
    if flip {
        let next = !src.enabled;
        if let Some(row) = p
            .sources
            .iter_mut()
            .flatten()
            .find(|r| r.plugin_name == name)
        {
            row.enabled = next;
        }
        p.loading = true;
        cmds.push(Cmd::Environment(Request::new(
            Target::checkout(repo_id),
            Action::Toggle {
                plugin: name.into(),
                enabled: next,
            },
        )));
    }
    if expand && !p.expanded.remove(name) {
        p.expanded.insert(name.to_string());
        if show_settings && !p.overrides_loaded.contains(name) {
            cmds.push(Cmd::EnvRepoOverrides {
                repo_id: repo_id.into(),
                plugin: name.into(),
            });
        }
    }
    if !p.expanded.contains(name) {
        return resolve;
    }
    if has_error && !show_settings {
        error_disclosure(ui, t_, p, name, src.error.as_deref().unwrap_or(""));
    }
    if show_settings && let Some(info) = info {
        settings_drawer(ui, t_, p, repo_id, &info, cmds);
    }
    resolve
}

/// `ErrorDisclosure`: the raw error and Copy.
fn error_disclosure(
    ui: &mut Ui,
    t_: &ThemeTokens,
    p: &mut EnvPanelState,
    plugin: &str,
    error: &str,
) {
    ui.add_space(6.0);
    egui::Frame::NONE
        .fill(t_.c.selected_bg)
        .corner_radius(radius(3.0))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt(("env-error", plugin))
                .max_height(240.0)
                .show(ui, |ui| kit::mono_text(ui, error, 11.0, t_.c.text_primary));
        });
    let now = ui.input(|i| i.time);
    let copied = p
        .copied
        .as_ref()
        .is_some_and(|(n, at)| n == plugin && now - at < 1.5);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
        let label = if copied {
            st("env_panel_copied")
        } else {
            st("env_panel_copy")
        };
        let r = kit::small_btn(ui, t_, label).on_hover_text(st("env_panel_copy_tooltip"));
        if r.clicked() {
            ui.ctx().copy_text(error.to_string());
            p.copied = Some((plugin.to_string(), now));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(1500));
        }
    });
    ui.add_space(4.0);
}

/// `ProviderSettingsDrawer`: each field shows the repo override, else the
/// global value; overridden fields offer "Use global default".
fn settings_drawer(
    ui: &mut Ui,
    t_: &ThemeTokens,
    p: &mut EnvPanelState,
    repo_id: &str,
    info: &EnvPluginInfo,
    cmds: &mut Vec<Cmd>,
) {
    let plugin = info.name.as_str();
    let overrides = p.overrides.get(plugin).cloned().unwrap_or_default();
    let mut changes: Vec<(String, Option<serde_json::Value>)> = Vec::new();
    let top = ui.cursor().min;
    egui::Frame::NONE
        .fill(t_.c.selected_bg)
        .inner_margin(egui::Margin {
            left: 32,
            right: 16,
            top: 12,
            bottom: 12,
        })
        .outer_margin(egui::Margin::symmetric(0, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 12.0;
            for field in &info.settings_schema {
                let key = field.key().to_string();
                let overridden = overrides.contains_key(&key);
                let value = overrides
                    .get(&key)
                    .or_else(|| info.setting_values.get(&key))
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let buf_key = format!("{plugin}\0{key}");
                let picked = field_input(ui, t_, field, &value, &mut p.buffers, &buf_key);
                if let Some(v) = picked {
                    changes.push((key.clone(), v));
                }
                if overridden
                    && kit::link_btn(
                        ui,
                        st("env_panel_use_global_default"),
                        11.0,
                        t_.c.text_dim,
                        t_.c.text_primary,
                    )
                    .on_hover_text(st("env_panel_clear_override_tooltip"))
                    .clicked()
                {
                    p.buffers.remove(&buf_key);
                    changes.push((key, None));
                }
            }
        });
    let bottom = ui.cursor().min.y;
    ui.painter().vline(
        top.x + 1.0,
        top.y + 4.0..=bottom - 4.0,
        Stroke::new(2.0, t_.c.divider),
    );
    for (key, value) in changes {
        let o = p.overrides.entry(plugin.to_string()).or_default();
        match &value {
            Some(v) if !v.is_null() => {
                o.insert(key.clone(), v.clone());
            }
            _ => {
                o.remove(&key);
            }
        }
        cmds.push(Cmd::SetEnvRepoOverride {
            repo_id: repo_id.into(),
            plugin: plugin.into(),
            key,
            value,
        });
    }
}

/// `PluginSettingInput`; returns `Some(new value)` (`Some(None)` clears).
fn field_input(
    ui: &mut Ui,
    t_: &ThemeTokens,
    field: &PluginSettingField,
    value: &serde_json::Value,
    buffers: &mut HashMap<String, String>,
    buf_key: &str,
) -> Option<Option<serde_json::Value>> {
    let label = |ui: &mut Ui, text: &str, desc: &Option<String>| {
        crate::ui::primitives::label(
            ui,
            crate::ui::primitives::text_font(text, sans(13.0, Weight::Medium), t_.c.text_primary),
        );
        if let Some(d) = desc {
            kit::hint(ui, d, 12.0, t_.c.text_muted);
        }
    };
    let id = Id::unique(("env-setting", buf_key));
    let mut out = None;
    match field {
        PluginSettingField::Boolean {
            label: l,
            description,
            ..
        } => {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let mut on = value.as_bool() == Some(true);
                if crate::ui::primitives::switch(ui, t_, &mut on).changed() {
                    out = Some(Some(serde_json::Value::Bool(on)));
                }
                ui.vertical(|ui| label(ui, l, description));
            });
        }
        PluginSettingField::Text {
            label: l,
            description,
            default,
            placeholder,
            ..
        } => {
            label(ui, l, description);
            let shown = value
                .as_str()
                .map(str::to_string)
                .or_else(|| default.clone())
                .unwrap_or_default();
            let focused = ui.memory(|m| m.has_focus(id));
            let buf = buffers.entry(buf_key.to_string()).or_default();
            if !focused {
                *buf = shown;
            }
            let w = ui.available_width().min(360.0);
            let r = widgets::text_field(ui, t_, id, buf, placeholder.as_deref().unwrap_or(""), w);
            // Saved per keystroke: leaving the page never loses an edit.
            if r.changed() {
                out = Some((!buf.is_empty()).then(|| serde_json::Value::String(buf.clone())));
            }
        }
        PluginSettingField::Number {
            label: l,
            description,
            default,
            unit,
            ..
        } => {
            label(ui, l, description);
            let shown = match value {
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::String(s) if s.trim().parse::<f64>().is_ok() => s.clone(),
                _ => String::new(),
            };
            let focused = ui.memory(|m| m.has_focus(id));
            let buf = buffers.entry(buf_key.to_string()).or_default();
            if !focused {
                *buf = shown;
            }
            let hint = default.map(|d| d.to_string()).unwrap_or_default();
            ui.horizontal(|ui| {
                let r = widgets::text_field(ui, t_, id, buf, &hint, 80.0);
                if let Some(u) = unit {
                    kit::hint(ui, u, 12.0, t_.c.text_muted);
                }
                if r.changed() {
                    let raw = buf.trim();
                    out = Some(if raw.is_empty() {
                        None
                    } else if let Some(n) = raw
                        .parse::<f64>()
                        .ok()
                        .and_then(serde_json::Number::from_f64)
                    {
                        let v = if n
                            .as_f64()
                            .is_some_and(|f| f.fract() == 0.0 && f.abs() < 9e15)
                        {
                            serde_json::json!(n.as_f64().unwrap_or(0.0) as i64)
                        } else {
                            serde_json::Value::Number(n)
                        };
                        Some(v)
                    } else {
                        Some(serde_json::Value::String(raw.to_string()))
                    });
                }
            });
        }
        PluginSettingField::Select {
            label: l,
            description,
            default,
            options,
            ..
        } => {
            label(ui, l, description);
            let current = value
                .as_str()
                .map(str::to_string)
                .or_else(|| default.clone())
                .unwrap_or_default();
            let opts: Vec<(&str, &str)> = options
                .iter()
                .map(|o| (o.value.as_str(), o.label.as_str()))
                .collect();
            let labels: Vec<&str> = opts.iter().map(|o| o.1).collect();
            let w = widgets::select_width(ui, &labels).min(ui.available_width());
            if let Some(v) = widgets::select(ui, t_, id, &current, &opts, w) {
                out = Some((!v.is_empty()).then(|| serde_json::Value::String(v.to_string())));
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "env_panel_tests.rs"]
mod tests;
