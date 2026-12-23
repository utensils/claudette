//! `PinnedPromptEditor` and its launch model row
//! (`PinnedPromptModelPicker`), driven by `pinned_prompts::manager`.

use std::collections::HashSet;

use egui::{Id, Key, Ui};

use super::kit::{self, s_t};
use super::pinned_logic::{self as logic, Entry, Scope};
use super::pinned_prompts::{EditorKey, flush};
use crate::backend::settings::agents::Cmd;
use crate::backend::settings::agents::ops::PromptFields;
use crate::i18n::tf;
use crate::state::AppState;
use crate::theme::fonts::Weight;
use crate::ui::primitives::{Level, segmented, surface};
use crate::views::Cx;
use crate::views::settings::widgets;

pub(super) fn editor(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    entries: &[Entry],
    repo: Option<&str>,
    repo_name: &str,
    cmds: &mut Vec<Cmd>,
) {
    let t_ = cx.t;
    let models = super::new_chat::launch_models(s);
    let combined = repo.is_some() && s.settings_ui.section == "pinned-prompts";
    let name_id = Id::unique(("pinned-name", repo));
    let body_id = Id::unique(("pinned-body", repo));
    let editing = s
        .settings_ui
        .last_focus
        .is_some_and(|id| id == name_id || id == body_id);
    let body_active = s.settings_ui.last_focus == Some(body_id);
    let mut do_flush = editing
        && ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND, Key::Enter)
                || i.consume_key(egui::Modifiers::CTRL, Key::Enter)
        });
    let mut delete: Option<(i64, Scope)> = None;
    let mut discard = false;
    let mut duplicate: Option<(Scope, PromptFields)> = None;
    {
        let p = &mut s.settings_ui.agents.pinned;
        let Some(ed) = p.editor.as_mut() else { return };
        let saved_id = match ed.key {
            EditorKey::Saved(id) => Some(id),
            EditorKey::Draft(_) => ed.created,
        };
        let saved_entry = saved_id.and_then(|id| entries.iter().find(|e| e.prompt.id == id));
        let mode_saved = saved_id.is_some();
        let dirty = !logic::fields_equal(&ed.fields, &ed.initial);
        if std::mem::take(&mut p.focus_name) {
            ui.memory_mut(|m| m.request_focus(name_id));
        }
        surface(ui, t_, Level::Raised, 16.0, |ui| {
            ui.set_width(ui.available_width());
            crate::views::settings::a11y::group(ui, s_t("pinned_prompts_editor_label"));
            // Preview.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                kit::inline_status(
                    ui,
                    t_,
                    s_t("pinned_prompts_preview_label"),
                    Some(t_.c.text_dim),
                );
            });
            let pill = if ed.fields.display_name.trim().is_empty() {
                s_t("pinned_prompts_display_name_label").to_string()
            } else {
                ed.fields.display_name.trim().to_string()
            };
            kit::chip(ui, t_, &pill, None);
            let summary = match saved_entry {
                Some(e) => logic::summary(
                    &e.prompt,
                    s_t("pinned_prompts_summary_sends"),
                    s_t("pinned_prompts_summary_inserts"),
                    s_t("pinned_prompts_summary_new_chat"),
                ),
                None => s_t("pinned_prompts_draft_row").to_string(),
            };
            kit::inline_status(ui, t_, &summary, Some(t_.c.text_dim));
            ui.add_space(12.0);

            // Name + Available in.
            let repo_only = tf(
                "settings",
                "pinned_prompts_available_repo_only",
                &[("repo", &repo_name)],
            );
            let global = s_t("pinned_prompts_head_global");
            let options = [("repo", repo_only.as_str()), ("global", global)];
            kit::pairs(ui, 2, |ui, i| {
                if i == 0 {
                    kit::small_label(ui, t_, s_t("pinned_prompts_name"));
                    let w = ui.available_width();
                    let id = name_id;
                    let r = widgets::text_field(
                        ui,
                        t_,
                        id,
                        &mut ed.fields.display_name,
                        s_t("pinned_prompts_display_name_placeholder"),
                        w,
                    );
                    if r.lost_focus() {
                        do_flush = true;
                    }
                } else {
                    kit::small_label(ui, t_, s_t("pinned_prompts_available_in"));
                    if combined && !mode_saved && ed.inflight.is_none() {
                        let value = if ed.scope == Scope::Repo {
                            "repo"
                        } else {
                            "global"
                        };
                        if let Some(value) = widgets::select(
                            ui,
                            t_,
                            Id::unique(("pinned-scope", repo)),
                            value,
                            &options,
                            ui.available_width(),
                        ) {
                            ed.scope = if value == "repo" {
                                Scope::Repo
                            } else {
                                Scope::Global
                            };
                            ed.error = None;
                        }
                    } else {
                        let label = if ed.scope == Scope::Repo {
                            &repo_only
                        } else {
                            global
                        };
                        kit::text(ui, label, 13.0, Weight::Regular, t_.c.text_primary);
                        kit::hint(ui, t_, s_t("pinned_prompts_scope_static_hint"));
                    }
                }
            });

            // Prompt body.
            kit::small_label(ui, t_, s_t("pinned_prompts_prompt_label"));
            let anchor = egui::Rect::from_min_size(
                ui.next_widget_position(),
                egui::vec2(ui.available_width(), 90.),
            );
            if body_active && anchor.intersects(ui.clip_rect()) {
                ed.slash.show(
                    ui,
                    t_,
                    anchor,
                    body_id,
                    &p.commands,
                    &mut ed.fields.prompt,
                    crate::ui::slash::Mode::Insert,
                );
            }
            let body = widgets::text_area(
                ui,
                t_,
                body_id,
                &mut ed.fields.prompt,
                4,
                false,
                s_t("pinned_prompts_prompt_placeholder"),
            );
            if body.lost_focus() {
                do_flush = true;
            }
            if editing && !ed.confirm_delete && ui.input(|i| i.key_pressed(Key::Escape)) {
                do_flush = false;
                if !mode_saved && !dirty {
                    discard = true;
                } else {
                    ed.fields = ed.initial.clone();
                    ed.error = None;
                }
            }
            kit::hint(ui, t_, s_t("pinned_prompts_prompt_hint"));
            ui.add_space(12.0);

            // When clicked / Runs in.
            kit::pairs(ui, 2, |ui, i| {
                if i == 0 {
                    kit::small_label(ui, t_, s_t("pinned_prompts_when_clicked"));
                    let mut v = ed.fields.auto_send;
                    let opts = [
                        (false, s_t("pinned_prompts_when_insert")),
                        (true, s_t("pinned_prompts_when_send")),
                    ];
                    if segmented(ui, t_, &mut v, &opts).changed() {
                        ed.fields.auto_send = v;
                        do_flush = true;
                    }
                } else {
                    kit::small_label(ui, t_, s_t("pinned_prompts_runs_in"));
                    let mut v = ed.fields.new_session;
                    let opts = [
                        (false, s_t("pinned_prompts_runs_this_chat")),
                        (true, s_t("pinned_prompts_runs_new_chat")),
                    ];
                    if segmented(ui, t_, &mut v, &opts).changed() {
                        ed.fields.new_session = v;
                        do_flush = true;
                    }
                }
            });

            // Before it runs.
            kit::small_label(ui, t_, s_t("pinned_prompts_before_it_runs"));
            do_flush |= model_row(ui, cx, &mut ed.fields, &models, repo);
            for (label, which) in [
                ("pinned_prompts_override_plan_mode", 0),
                ("pinned_prompts_override_fast_mode", 1),
                ("pinned_prompts_override_thinking", 2),
                ("pinned_prompts_override_chrome", 3),
            ] {
                let slot = match which {
                    0 => &mut ed.fields.plan_mode,
                    1 => &mut ed.fields.fast_mode,
                    2 => &mut ed.fields.thinking_enabled,
                    _ => &mut ed.fields.chrome_enabled,
                };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(12.0, 4.0);
                    ui.allocate_ui(egui::vec2(140.0, 32.0), |ui| {
                        kit::text(ui, s_t(label), 13.0, Weight::Regular, t_.c.text_primary);
                    });
                    let mut v = *slot;
                    let opts = [
                        (None, s_t("pinned_prompts_override_inherit")),
                        (Some(true), s_t("pinned_prompts_override_on")),
                        (Some(false), s_t("pinned_prompts_override_off")),
                    ];
                    if segmented(ui, t_, &mut v, &opts).changed() {
                        *slot = v;
                        do_flush = true;
                    }
                });
                ui.add_space(4.0);
            }
            kit::hint(ui, t_, s_t("pinned_prompts_inherit_hint"));
            if let Some(e) = &ed.error {
                kit::error(ui, t_, e);
            }
            if !mode_saved {
                kit::hint(ui, t_, s_t("pinned_prompts_unsaved_draft"));
            }
            ui.add_space(16.0);

            // Keep the confirmation and both actions in the visible column.
            if ed.confirm_delete {
                kit::text(
                    ui,
                    s_t("pinned_prompts_confirm_delete_title"),
                    13.0,
                    Weight::Medium,
                    t_.c.text_primary,
                );
                kit::hint(ui, t_, s_t("pinned_prompts_confirm_delete_subtitle"));
                ui.add_space(8.);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
                if ed.confirm_delete {
                    if kit::button(ui, t_, s_t("pinned_prompts_keep"), true).clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        ed.confirm_delete = false;
                    }
                    if kit::danger_button(ui, t_, s_t("pinned_prompts_delete_prompt"), true)
                        .clicked()
                        && let Some(e) = saved_entry
                    {
                        delete = Some((e.prompt.id, e.scope));
                    }
                } else {
                    let label = if mode_saved {
                        "pinned_prompts_delete_prompt"
                    } else {
                        "pinned_prompts_cancel_draft"
                    };
                    if kit::danger_button(ui, t_, s_t(label), true).clicked() {
                        if mode_saved {
                            ed.confirm_delete = true;
                        } else {
                            discard = true;
                        }
                    }
                    if mode_saved
                        && let Some(e) = saved_entry
                        && kit::button(ui, t_, s_t("pinned_prompts_duplicate"), true).clicked()
                    {
                        duplicate = Some((e.scope, PromptFields::of(&e.prompt)));
                    }
                    kit::inline_status(ui, t_, s_t("pinned_prompts_autosave"), Some(t_.c.text_dim));
                }
            });
        });
    }
    let p = &mut s.settings_ui.agents.pinned;
    if discard {
        p.editor = None;
        p.selected = None;
    }
    if let Some((id, scope)) = delete {
        p.editor = None;
        p.selected = None;
        let repo_id = match scope {
            Scope::Repo => repo.map(str::to_string),
            Scope::Global => None,
        };
        cmds.push(Cmd::DeletePinned { id, repo_id });
    }
    if let Some((scope, mut f)) = duplicate {
        let names: HashSet<String> = entries
            .iter()
            .filter(|e| e.scope == scope)
            .map(|e| e.prompt.display_name.clone())
            .collect();
        let first = tf(
            "settings",
            "pinned_prompts_copy_suffix",
            &[("name", &f.display_name)],
        );
        f.display_name = logic::duplicate_name(&first, &names);
        let repo_id = match scope {
            Scope::Repo => repo.map(str::to_string),
            Scope::Global => None,
        };
        if let Some(ed) = &p.editor {
            p.seq += 1;
            p.duplicate = Some((p.seq, ed.key));
            cmds.push(Cmd::CreatePinned {
                repo_id,
                fields: f,
                token: p.seq,
            });
        }
    }
    if do_flush {
        flush(s);
    }
}

/// The launch "Model" row (`PinnedPromptModelPicker`). Returns true when
/// the choice changed.
fn model_row(
    ui: &mut Ui,
    cx: &Cx,
    f: &mut PromptFields,
    models: &[(String, String, Option<String>, String)],
    repo: Option<&str>,
) -> bool {
    let t_ = cx.t;
    const INHERIT: &str = "__inherit__";
    let current = f
        .model
        .as_deref()
        .map(|m| logic::model_option_value(m, f.model_provider.as_deref()));
    let found = current
        .as_ref()
        .is_some_and(|c| models.iter().any(|(v, ..)| v == c));
    let mut opts: Vec<(String, String)> = vec![(
        INHERIT.into(),
        s_t("pinned_prompts_launch_model_inherit").into(),
    )];
    let stale = current.clone().filter(|_| !found);
    if let (Some(v), Some(m)) = (&stale, &f.model) {
        opts.push((
            v.clone(),
            tf(
                "settings",
                "pinned_prompts_launch_model_unavailable",
                &[("model", m)],
            ),
        ));
    }
    opts.extend(models.iter().map(|(v, l, ..)| (v.clone(), l.clone())));
    let mut changed = false;
    let row_width = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(12.0, 4.0);
        ui.allocate_ui(egui::vec2(140.0, 32.0), |ui| {
            kit::text(
                ui,
                s_t("pinned_prompts_launch_model"),
                13.0,
                Weight::Regular,
                t_.c.text_primary,
            );
        });
        let w = if row_width < 360.0 {
            row_width
        } else {
            ui.available_width().min(320.0)
        };
        let value = current.clone().unwrap_or_else(|| INHERIT.into());
        if let Some(v) =
            kit::select_owned(ui, t_, Id::unique(("pinned-model", repo)), &value, &opts, w)
        {
            if v == INHERIT {
                f.model = None;
                f.model_provider = None;
            } else if let Some((_, _, provider, id)) = models.iter().find(|(o, ..)| *o == v) {
                f.model = Some(id.clone());
                f.model_provider = Some(provider.clone().unwrap_or_else(|| "anthropic".into()));
            }
            changed = true;
        }
    });
    if stale.is_some() {
        kit::hint(ui, t_, s_t("pinned_prompts_launch_model_unavailable_hint"));
    }
    ui.add_space(4.0);
    changed
}
