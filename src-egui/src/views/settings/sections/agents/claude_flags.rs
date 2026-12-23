//! Agents › Claude CLI flags (`ClaudeFlagsSettings` + `ClaudeFlagRow`), and
//! the repository page's override editor (`scope = repo`).
//!
//! The first visit shares lazy `claude --help` discovery with chat. A Retry
//! updates both the editor and the CLI options used on the next turn.

use std::collections::{HashMap, HashSet};

use claudette::claude_help::ClaudeFlagDef;
use egui::{Id, Sense, Ui, vec2};

use super::flags_logic::{self as logic, Filter, InputKind};
use super::kit::{self, s_t, send};
use crate::backend::settings::agents::ops::FlagState;
use crate::backend::settings::agents::{Cmd, Update};
use crate::i18n::tf;
use crate::state::AppState;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{radius, truncated};
use crate::views::Cx;
use crate::views::settings::widgets;

#[derive(Debug, Default)]
pub struct FlagsUi {
    defs_requested: bool,
    defs: Option<std::sync::Arc<[ClaudeFlagDef]>>,
    defs_error: Option<String>,
    discovering: bool,
    states_requested: HashSet<Option<String>>,
    states: HashMap<Option<String>, FlagState>,
    state_error: Option<String>,
    query: String,
    filter: Filter,
    /// Text value buffers while a value field is edited.
    bufs: HashMap<(Option<String>, String), String>,
}

/// The flags this `claude` accepts, asked for on the first call.
pub fn known(s: &mut AppState) -> &[ClaudeFlagDef] {
    let f = &mut s.settings_ui.agents.flags;
    if !f.defs_requested {
        f.defs_requested = true;
        f.discovering = true;
        send(s, Cmd::LoadFlagDefs { refresh: false });
    }
    s.settings_ui.agents.flags.defs.as_deref().unwrap_or(&[])
}

impl FlagsUi {
    pub fn remount(&mut self) {
        self.states_requested.clear();
        self.state_error = None;
        self.bufs.clear();
        if self.defs.as_ref().is_none_or(|d| d.is_empty()) {
            self.defs_requested = false;
        }
    }
}

/// Save value fields that were typed in but not yet committed.
pub(super) fn flush(s: &mut AppState) {
    let f = &mut s.settings_ui.agents.flags;
    let cmds: Vec<Cmd> = f
        .bufs
        .drain()
        .filter_map(|((repo_id, name), buf)| {
            let state = f.states.get(&repo_id)?;
            // Only a row that is still set at this scope has a value field.
            let stored = match repo_id {
                Some(_) => state.repo.get(&name)?,
                None => state.global.get(&name)?,
            };
            (stored.value.as_deref().unwrap_or("") != buf).then(|| Cmd::SetFlag {
                enabled: stored.enabled,
                value: (!buf.is_empty()).then_some(buf),
                repo_id,
                name,
            })
        })
        .collect();
    for c in cmds {
        send(s, c);
    }
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let f = &mut s.settings_ui.agents.flags;
    match u {
        Update::FlagDefs(Ok(defs)) => {
            f.discovering = false;
            f.defs_error = None;
            f.defs = Some(defs);
        }
        Update::FlagDefs(Err(e)) => {
            f.discovering = false;
            f.defs_error = Some(e);
        }
        Update::FlagState { repo_id, result } => match result {
            Ok(st) => {
                f.state_error = None;
                f.states.insert(repo_id.clone(), st.clone());
                crate::views::chat::tabs::remember_flags(s, repo_id.as_deref(), &st);
            }
            Err(e) => f.state_error = Some(e),
        },
        _ => {}
    }
}

pub fn show_page(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    widgets::section_title(ui, cx.t, s_t("claude_flags_title"));
    kit::hint(ui, cx.t, s_t("claude_flags_description"));
    editor(ui, s, cx, None);
}

/// The flags editor for `repo` (`None` = global).
pub fn editor(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo: Option<&str>) {
    let t_ = cx.t;
    let scope = repo.map(str::to_string);
    let f = &mut s.settings_ui.agents.flags;
    let mut cmds = Vec::new();
    if !f.defs_requested {
        f.defs_requested = true;
        f.discovering = true;
        cmds.push(Cmd::LoadFlagDefs { refresh: false });
    }
    if f.states_requested.insert(scope.clone()) {
        cmds.push(Cmd::LoadFlagState {
            repo_id: scope.clone(),
        });
    }
    let defs = f.defs.clone().filter(|d| !d.is_empty());
    if f.discovering && defs.is_none() {
        kit::hint(ui, t_, s_t("claude_flags_loading"));
    } else if defs.is_none() && f.defs.is_some() || f.defs_error.is_some() {
        ui.add_space(12.0);
        let mut retry = false;
        let discovering = f.discovering;
        // `.claudeFlagsError`: a red wash and border, the button at the right.
        egui::Frame::NONE
            .fill(t_.c.status_stopped.gamma_multiply(0.08))
            .stroke(egui::Stroke::new(
                1.0,
                t_.c.status_stopped.gamma_multiply(0.3),
            ))
            .corner_radius(radius(t_.radii.md))
            .inner_margin(egui::Margin::symmetric(19, 11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 70.0).max(1.0));
                        let msg = if f.defs_error.is_some() {
                            s_t("claude_flags_error_load")
                        } else {
                            s_t("claude_flags_empty")
                        };
                        kit::text(ui, msg, 13.0, Weight::Regular, t_.c.text_primary);
                        if let Some(e) = &f.defs_error {
                            kit::hint(ui, t_, e);
                        }
                    });
                    retry = kit::icon_btn(ui, t_, None, s_t("claude_flags_retry"), !discovering)
                        .clicked();
                });
            });
        if retry {
            f.discovering = true;
            f.defs_error = None;
            cmds.push(Cmd::LoadFlagDefs { refresh: true });
        }
    }
    if let Some(e) = &f.state_error {
        kit::error(ui, t_, e);
    }
    let state = f.states.get(&scope).cloned();
    for c in cmds {
        send(s, c);
    }
    let (Some(defs), Some(state)) = (defs, state) else {
        return;
    };
    let is_repo = repo.is_some();
    let part = logic::partition(&defs, &state, is_repo);
    let mut out: Vec<Cmd> = Vec::new();
    if !is_repo {
        kit::caps_heading(
            ui,
            t_,
            s_t("claude_flags_configured_heading"),
            Some(part.configured.len()),
        );
        if part.configured.is_empty() {
            empty(ui, cx, s_t("claude_flags_no_configured"));
        }
        for d in &part.configured {
            flag_row(
                ui,
                s,
                cx,
                d,
                &state,
                &scope,
                Variant::Editable,
                false,
                &mut out,
            );
        }
    } else {
        kit::caps_heading(
            ui,
            t_,
            s_t("claude_flags_repo_overrides_heading"),
            Some(part.repo_overrides.len()),
        );
        if part.repo_overrides.is_empty() {
            empty(ui, cx, s_t("claude_flags_no_overrides"));
        }
        for d in &part.repo_overrides {
            flag_row(
                ui,
                s,
                cx,
                d,
                &state,
                &scope,
                Variant::Editable,
                false,
                &mut out,
            );
        }
        if !part.inherited.is_empty() {
            kit::caps_heading(
                ui,
                t_,
                s_t("claude_flags_inherited_heading"),
                Some(part.inherited.len()),
            );
            let names: HashSet<&str> = part
                .repo_overrides
                .iter()
                .map(|d| d.name.as_str())
                .collect();
            for d in &part.inherited {
                let overridden = names.contains(d.name.as_str());
                flag_row(
                    ui,
                    s,
                    cx,
                    d,
                    &state,
                    &scope,
                    Variant::Inherited,
                    overridden,
                    &mut out,
                );
            }
        }
    }

    // Browse.
    kit::caps_heading(ui, t_, s_t("claude_flags_browse_heading"), None);
    let f = &mut s.settings_ui.agents.flags;
    let options = [
        ("all", s_t("claude_flags_filter_all")),
        ("boolean", s_t("claude_flags_filter_boolean")),
        ("takes_value", s_t("claude_flags_filter_takes_value")),
        ("dangerous", s_t("claude_flags_filter_dangerous")),
    ];
    let filter_width = widgets::select_width(ui, &options.map(|(_, label)| label));
    let width = ui.available_width();
    let stacked = width < widgets::INPUT_MIN_W + filter_width + 98.;
    let shown = ui
        .horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 6.);
            widgets::text_field(
                ui,
                t_,
                Id::unique(("flag-search", repo)),
                &mut f.query,
                s_t("claude_flags_search_placeholder"),
                if stacked { width } else { widgets::INPUT_MIN_W },
            );
            let w = filter_width.min((width - 86.).max(80.));
            // select_sized clamps to the current line, so open a new row first.
            ui.allocate_ui(vec2(w, widgets::INPUT_H), |ui| {
                let picked = crate::views::settings::a11y::next(
                    ui,
                    egui::accesskit::Role::ComboBox,
                    s_t("claude_flags_filter_label"),
                    |ui| {
                        widgets::select(
                            ui,
                            t_,
                            Id::unique(("flag-filter", repo)),
                            f.filter.value(),
                            &options,
                            w,
                        )
                    },
                );
                if let Some(v) = picked {
                    f.filter = Filter::from_value(v);
                }
            });
            let shown = logic::filter(&part.browse, &f.query, f.filter);
            let count = tf(
                "settings",
                "claude_flags_browse_count",
                &[("shown", &shown.len()), ("total", &part.browse.len())],
            );
            kit::inline_status(ui, t_, &count, Some(t_.c.text_dim));
            shown
        })
        .inner;
    ui.add_space(8.0);
    egui::Frame::NONE
        .stroke(egui::Stroke::new(1.0, t_.c.divider))
        .corner_radius(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut rows = |ui: &mut Ui| {
                if shown.is_empty() {
                    let k = if part.browse.is_empty() {
                        "claude_flags_empty"
                    } else {
                        "claude_flags_no_match"
                    };
                    empty(ui, cx, s_t(k));
                }
                for d in &shown {
                    flag_row(
                        ui,
                        s,
                        cx,
                        d,
                        &state,
                        &scope,
                        Variant::Browse,
                        false,
                        &mut out,
                    );
                }
            };
            // In a short window an inner scroller could be as small as a
            // single option. Let the surrounding settings page scroll it.
            if ui.ctx().content_rect().height() < 680. {
                rows(ui);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(("flag-browse", repo))
                    .min_scrolled_height(180.)
                    .max_height(480.)
                    .show(ui, rows);
            }
        });
    for c in out {
        send(s, c);
    }
}

fn empty(ui: &mut Ui, cx: &Cx, s: &str) {
    ui.add_space(12.0);
    let g = widgets::galley(
        ui,
        s,
        egui::FontId::new(12.0, egui::FontFamily::Proportional),
        cx.t.c.text_dim,
    );
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    ui.painter()
        .galley(r.min + vec2(4.0, 0.0), g, cx.t.c.text_dim);
    ui.add_space(12.0);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Editable,
    Inherited,
    Browse,
}

/// One `ClaudeFlagRow`: checkbox · name / short / badges · description ·
/// value · action.
#[allow(clippy::too_many_arguments)]
fn flag_row(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    d: &ClaudeFlagDef,
    state: &FlagState,
    scope: &Option<String>,
    variant: Variant,
    overridden: bool,
    out: &mut Vec<Cmd>,
) {
    let t_ = cx.t;
    let is_repo = scope.is_some();
    let row = match variant {
        Variant::Inherited => logic::row_state(d, state, false),
        Variant::Browse => logic::RowState {
            enabled: false,
            value: String::new(),
            is_override: false,
        },
        Variant::Editable => logic::row_state(d, state, is_repo),
    };
    let editable = variant == Variant::Editable;
    let kind = logic::input_kind(d);
    let value_opt = |v: &str| (!v.is_empty()).then(|| v.to_string());
    let label = if is_repo {
        s_t("claude_flags_override")
    } else {
        s_t("claude_flags_add")
    };
    let measure = |text: &str, font| widgets::galley(ui, text, font, t_.c.text_dim).size().x;
    let action_width = if editable {
        24.
    } else if overridden {
        0.
    } else {
        measure(label, crate::theme::fonts::Type::Caption.font()) + 16.
    };
    let badge_width = |key| measure(&s_t(key).to_uppercase(), sans(10., Weight::SemiBold)) + 22.;
    let extras = d
        .short
        .as_ref()
        .map_or(0., |short| measure(short, sans(12., Weight::Regular)) + 10.)
        + if d.is_dangerous {
            badge_width("claude_flags_danger_badge")
        } else {
            0.
        }
        + if overridden {
            badge_width("claude_flags_overridden_badge")
        } else {
            0.
        };
    let has_value = kind != InputKind::None && (editable || !row.value.is_empty());
    let width = ui.available_width();
    let header_space = width - 16. - 32. - extras - action_width - 10.;
    let name_w = header_space.clamp(28., 200.);
    let inline = header_space >= name_w + 110. + if has_value { 210. } else { 0. };
    let mut changed = None;
    let mut action = None;
    let mut value_field = |ui: &mut Ui, field_width: f32| match (kind, editable) {
        (InputKind::Text, true) => {
            let key = (scope.clone(), d.name.clone());
            let id = Id::unique(("flag-value", scope, &d.name));
            // Keep the text through the frame that moves focus away, so
            // `lost_focus` still sees what was typed.
            let focused = ui.memory(|m| m.has_focus(id)) || s.settings_ui.last_focus == Some(id);
            let f = &mut s.settings_ui.agents.flags;
            let buf = f
                .bufs
                .entry(key.clone())
                .or_insert_with(|| row.value.clone());
            if !focused {
                *buf = row.value.clone();
            }
            let ph = d.value_placeholder.clone().unwrap_or_default();
            let r = widgets::text_field(ui, t_, id, buf, &ph, field_width);
            if r.lost_focus() && *buf != row.value {
                changed = Some(Cmd::SetFlag {
                    repo_id: scope.clone(),
                    name: d.name.clone(),
                    enabled: row.enabled,
                    value: value_opt(buf),
                });
            }
        }
        (InputKind::Select, true) => {
            let mut opts: Vec<(String, String)> = vec![(String::new(), "--".into())];
            opts.extend(
                d.enum_choices
                    .iter()
                    .flatten()
                    .map(|c| (c.clone(), c.clone())),
            );
            if let Some(v) = kit::select_owned(
                ui,
                t_,
                Id::unique(("flag-select", scope, &d.name)),
                &row.value,
                &opts,
                field_width,
            ) {
                changed = Some(Cmd::SetFlag {
                    repo_id: scope.clone(),
                    name: d.name.clone(),
                    enabled: row.enabled,
                    value: value_opt(&v),
                });
            }
        }
        (InputKind::None, _) => {}
        (_, false) => {
            if !row.value.is_empty() {
                let g = truncated(
                    ui,
                    &row.value,
                    mono(12.0, Weight::Regular),
                    t_.c.text_muted,
                    field_width,
                );
                let (r, resp) = ui.allocate_exact_size(g.size(), Sense::hover());
                ui.painter().galley(r.min, g, t_.c.text_muted);
                resp.on_hover_text(&row.value);
            }
        }
    };
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(28.);
                ui.spacing_mut().item_spacing.x = 10.;
                if kit::checkbox(ui, t_, row.enabled, "", editable) {
                    action = Some(Cmd::SetFlag {
                        repo_id: scope.clone(),
                        name: d.name.clone(),
                        enabled: !row.enabled,
                        value: value_opt(&row.value),
                    });
                }
                let ng = truncated(
                    ui,
                    &d.name,
                    mono(13.0, Weight::Medium),
                    t_.c.text_primary,
                    name_w,
                );
                let (r, resp) = ui.allocate_exact_size(ng.size(), Sense::hover());
                ui.painter().galley(r.min, ng, t_.c.text_primary);
                resp.on_hover_text(&d.name);
                if let Some(short) = &d.short {
                    kit::inline_status(ui, t_, short, Some(t_.c.text_dim));
                }
                if d.is_dangerous {
                    badge(
                        ui,
                        cx,
                        s_t("claude_flags_danger_badge"),
                        t_.c.accent_error,
                        t_.c.accent_error_hover,
                    )
                    .on_hover_text(s_t("claude_flags_danger_warning"));
                }
                if variant == Variant::Inherited && overridden {
                    badge(
                        ui,
                        cx,
                        s_t("claude_flags_overridden_badge"),
                        t_.c.text_dim,
                        t_.c.selected_bg,
                    );
                }

                if inline {
                    let desc_w = (ui.available_width()
                        - action_width
                        - 10.
                        - if has_value { 210. } else { 0. })
                    .max(1.);
                    let dg = truncated(
                        ui,
                        &d.description,
                        sans(12., Weight::Regular),
                        t_.c.text_dim,
                        desc_w,
                    );
                    let (r, resp) =
                        ui.allocate_exact_size(vec2(desc_w, dg.size().y), Sense::hover());
                    ui.painter().galley(r.min, dg, t_.c.text_dim);
                    if !d.description.is_empty() {
                        resp.on_hover_text(&d.description);
                    }
                    if has_value {
                        ui.allocate_ui(vec2(200., widgets::INPUT_H), |ui| value_field(ui, 200.));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if editable {
                        if crate::ui::primitives::icon_button(
                            ui,
                            t_,
                            "close",
                            s_t("claude_flags_clear"),
                            false,
                        )
                        .clicked()
                        {
                            action = Some(Cmd::ClearFlag {
                                repo_id: scope.clone(),
                                name: d.name.clone(),
                            });
                        }
                    } else if !overridden && kit::button(ui, t_, label, true).clicked() {
                        action = Some(Cmd::SetFlag {
                            repo_id: scope.clone(),
                            name: d.name.clone(),
                            enabled: logic::promote_enabled(d, state, is_repo),
                            value: value_opt(&logic::row_state(d, state, is_repo).value),
                        });
                    }
                });
            });
            if !inline {
                if !d.description.is_empty() {
                    kit::text(ui, &d.description, 12., Weight::Regular, t_.c.text_dim);
                }
                if has_value {
                    ui.add_space(4.);
                    value_field(ui, ui.available_width());
                }
            }
        });
    if let Some(command) = action.or(changed) {
        out.push(command);
    }
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y + 0.5,
        egui::Stroke::new(1.0, t_.c.divider),
    );
    ui.add_space(1.0);
}

fn badge(ui: &mut Ui, _cx: &Cx, s: &str, fg: egui::Color32, bg: egui::Color32) -> egui::Response {
    let g = widgets::galley(ui, &s.to_uppercase(), sans(10.0, Weight::SemiBold), fg);
    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(12.0, 2.0), Sense::hover());
    ui.painter().rect_filled(r, radius(3.0), bg);
    ui.painter().galley(r.min + vec2(6.0, 1.0), g, fg);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::settings::agents::ops::FlagVal;

    #[test]
    fn leaving_saves_a_typed_value_of_a_set_flag_only() {
        let mut s = AppState::default();
        let f = &mut s.settings_ui.agents.flags;
        let mut st = FlagState::default();
        st.global.insert(
            "--model".into(),
            FlagVal {
                enabled: true,
                value: Some("a".into()),
            },
        );
        f.states.insert(None, st);
        f.bufs.insert((None, "--model".into()), "b".into());
        // Cleared since it was drawn: it must not come back.
        f.bufs.insert((None, "--gone".into()), "x".into());
        flush(&mut s);
        assert_eq!(s.outbox.len(), 1);
        assert!(s.settings_ui.agents.flags.bufs.is_empty());
    }
}
