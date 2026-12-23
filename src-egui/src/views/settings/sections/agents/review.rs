//! A project's pull request review prompt and model.

use claudette::pr_review::settings::ReviewSettingSource as Source;
use egui::text::{CCursor, CCursorRange};
use egui::{Id, TextEdit, Ui, vec2};

use super::kit::{self, s_t};
use crate::backend::review::{ReviewCmd, ReviewSettingsInfo};
use crate::i18n::tf;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::views::Cx;
use crate::views::project::{
    issue_text, model_label, model_value, provider_of, review_models, stored_model,
};
use crate::views::settings::{searchable, widgets};

/// The variables `build_review_prompt` replaces.
const VARIABLES: [&str; 6] = [
    "{number}", "{title}", "{url}", "{author}", "{branch}", "{base}",
];

#[derive(Debug, Default)]
pub struct ReviewForm {
    /// The prompt as typed; `None` while the box shows what is saved.
    draft: Option<String>,
    /// The draft last sent, so a second blur doesn't send it again.
    sent: Option<String>,
    /// A reset is on its way, and what was in the box when it was asked for.
    /// That gives way once it lands; anything typed since stays.
    resetting: Option<Option<String>>,
    /// Put the focus back in the box on the next frame.
    refocus: bool,
}

const MODEL_W: f32 = 260.0;
const PERMISSION_W: f32 = 160.0;

fn prompt_id() -> Id {
    Id::unique("repo-review-prompt")
}

pub(super) fn load(s: &mut AppState, repo: &str) {
    s.settings_ui.agents.repo.review = ReviewForm::default();
    s.reviews.settings.remove(repo);
    crate::review_state::load_settings(s, repo);
}

/// Blank, or the fallback typed back, means "no prompt of my own".
fn own_prompt(draft: &str, fallback: &str) -> Option<String> {
    let trimmed = draft.trim();
    (!trimmed.is_empty() && trimmed != fallback.trim()).then(|| draft.to_owned())
}

/// Save what is in the box if it differs from what is stored.
pub(super) fn save(s: &mut AppState, repo: &str) {
    let Some(Ok(info)) = s.reviews.settings.get(repo) else {
        return;
    };
    let form = &mut s.settings_ui.agents.repo.review;
    let Some(draft) = form.draft.clone() else {
        return;
    };
    let being_reset = form
        .resetting
        .as_ref()
        .is_some_and(|from| from.as_ref() == Some(&draft));
    if being_reset || form.sent.as_ref() == Some(&draft) {
        return;
    }
    // While a reset is on its way, what is stored is about to change.
    if form.resetting.is_none() && form.sent.is_none() && draft == info.settings.prompt.text {
        form.draft = None;
        return;
    }
    let prompt = own_prompt(&draft, &info.settings.without_user.prompt.text);
    form.sent = Some(draft);
    crate::review_state::write_settings(
        s,
        repo,
        ReviewCmd::SetPrompt {
            repo_id: repo.to_owned(),
            prompt,
        },
    );
}

/// Once nothing is on its way, a draft that is what got stored gives way to
/// the stored value. One that failed, or was typed since, stays.
fn acknowledge(s: &mut AppState, repo: &str, info: &ReviewSettingsInfo) -> bool {
    if s.reviews.settings_writes.contains_key(repo) {
        return false;
    }
    let settings = &info.settings;
    let form = &mut s.settings_ui.agents.repo.review;
    let reset = form.resetting.take();
    let was_reset = reset.is_some();
    if reset.is_some_and(|from| form.draft == from) {
        form.sent = None;
        if settings.prompt.source != Source::Settings {
            form.draft = None;
        }
        return true;
    }
    let Some(sent) = form.sent.take() else {
        return was_reset;
    };
    let own = settings.prompt.source == Source::Settings;
    let stored = match own_prompt(&sent, &settings.without_user.prompt.text) {
        Some(prompt) => own && settings.prompt.text.trim() == prompt.trim(),
        None => !own,
    };
    if stored && form.draft.as_ref() == Some(&sent) {
        form.draft = None;
    }
    true
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo: &str) {
    // The commands read the local database, so a remote project has none.
    if !s.repos.iter().any(|r| r.id == repo) {
        return;
    }
    let t = cx.t;
    kit::field_group(ui, t, |ui| {
        kit::field_label(ui, t, s_t("repo_review_title"));
        match s.reviews.settings.get(repo).cloned() {
            None => {
                let started = ui.data(|d| d.get_temp(prompt_id()));
                let started = started.unwrap_or_else(std::time::Instant::now);
                ui.data_mut(|d| d.insert_temp(prompt_id(), started));
                crate::ui::primitives::loading_label(
                    ui,
                    t,
                    crate::i18n::t("common", "loading"),
                    started,
                );
            }
            Some(Err(error)) => {
                kit::error(ui, t, &error);
                if kit::button(ui, t, s_t("repo_review_retry"), true).clicked() {
                    load(s, repo);
                }
            }
            Some(Ok(info)) => form(ui, s, t, repo, &info),
        }
    });
}

fn form(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo: &str, info: &ReviewSettingsInfo) {
    let settings = &info.settings;
    let fallback = &settings.without_user;
    if acknowledge(s, repo, info) {
        ui.ctx().request_repaint();
    }
    for problem in &settings.config_problems {
        kit::error(ui, t, problem);
    }
    if std::mem::take(&mut s.settings_ui.agents.repo.review.refocus) {
        ui.ctx().memory_mut(|m| m.request_focus(prompt_id()));
    }
    let draft = s.settings_ui.agents.repo.review.draft.clone();
    let mut reset = false;
    ui.horizontal_wrapped(|ui| {
        kit::small_label(ui, t, s_t("repo_review_prompt"));
    });
    let label = s_t(if fallback.prompt.source == Source::Repo {
        "repo_review_reset_repo"
    } else {
        "repo_review_reset_default"
    });
    let can_reset = settings.prompt.source == Source::Settings || draft.is_some();
    if kit::button(ui, t, label, can_reset).clicked() {
        reset = true;
    }
    let mut note = s_t(match settings.prompt.source {
        Source::Settings => "repo_review_prompt_source_settings",
        Source::Repo => "repo_review_prompt_source_repo",
        Source::Default | Source::Request => "repo_review_prompt_source_default",
    })
    .to_owned();
    if draft.as_ref().is_some_and(|d| *d != settings.prompt.text) {
        note.push(' ');
        note.push_str(s_t("repo_review_unsaved"));
    }
    kit::hint(ui, t, &note);
    ui.add_space(8.0);
    if settings.prompt.source == Source::Settings && fallback.prompt.source == Source::Repo {
        kit::small_label(ui, t, s_t("repo_from_config"));
        kit::read_only_pre(ui, t, &fallback.prompt.text);
    }
    if reset {
        let form = &mut s.settings_ui.agents.repo.review;
        form.resetting = Some(form.draft.clone());
        crate::review_state::write_settings(
            s,
            repo,
            ReviewCmd::SetPrompt {
                repo_id: repo.to_owned(),
                prompt: None,
            },
        );
        // Not now: the box would see this click as one elsewhere and let go.
        s.settings_ui.agents.repo.review.refocus = true;
        ui.ctx().request_repaint();
    }
    let mut text = s
        .settings_ui
        .agents
        .repo
        .review
        .draft
        .clone()
        .unwrap_or_else(|| settings.prompt.text.clone());
    let area = widgets::text_area(ui, t, prompt_id(), &mut text, 7, true, "");
    let name = s_t("repo_review_prompt");
    crate::views::settings::a11y::label(ui.ctx(), area.id, name);
    if area.changed() {
        s.settings_ui.agents.repo.review.draft = Some(text.clone());
    }
    if area.lost_focus() {
        save(s, repo);
    }
    // "Edit project prompt" on the project page opens settings here.
    if s.settings_ui.focus_review_prompt {
        s.settings_ui.focus_review_prompt = false;
        area.request_focus();
        area.scroll_to_me(Some(egui::Align::Center));
    }
    if let Some(error) = s.reviews.settings_error.get(repo) {
        kit::error(
            ui,
            t,
            &tf("settings", "repo_review_save_failed", &[("error", error)]),
        );
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        ui.label(
            egui::RichText::new(s_t("repo_review_insert"))
                .size(12.0)
                .color(t.c.text_dim),
        );
        for variable in VARIABLES {
            if kit::button(ui, t, variable, true).clicked() {
                let text = insert(ui.ctx(), &text, variable);
                s.settings_ui.agents.repo.review.draft = Some(text);
            }
        }
    });
    kit::hint(ui, t, s_t("repo_review_prompt_hint"));
    ui.add_space(12.0);
    // The model and the permissions share a line where there is room, the
    // spare width split between them.
    let spare = ui.available_width() - (MODEL_W + PERMISSION_W + 12.0);
    if spare >= 0.0 {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let column = |ui: &mut Ui, width: f32, add: &mut dyn FnMut(&mut Ui)| {
                let layout = egui::Layout::top_down(egui::Align::Min);
                ui.allocate_ui_with_layout(egui::vec2(width, 0.0), layout, |ui| {
                    ui.set_width(width);
                    add(ui);
                });
            };
            column(ui, MODEL_W + spare / 2.0, &mut |ui| {
                model_row(ui, s, t, repo, info);
            });
            column(ui, PERMISSION_W + spare / 2.0, &mut |ui| permissions(ui, t));
        });
    } else {
        model_row(ui, s, t, repo, info);
        ui.add_space(12.0);
        permissions(ui, t);
    }
    ui.add_space(12.0);
    kit::hint(ui, t, s_t("repo_review_rules_hint"));
    let id = Id::unique("repo-review-rules");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let summary = s_t("repo_review_rules_summary");
    let response = crate::ui::primitives::Button::ghost(summary)
        .small()
        .icon(if open {
            "chevron-down"
        } else {
            "chevron-right"
        })
        .show(ui, t);
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if open {
        kit::read_only_pre(ui, t, &settings.session_rules);
    }
}

/// Put `variable` where the cursor is, replacing any selection, or at the end
/// when the box never had one. Returns the new text.
fn insert(ctx: &egui::Context, text: &str, variable: &str) -> String {
    let mut state = TextEdit::load_state(ctx, prompt_id()).unwrap_or_default();
    let end = text.chars().count();
    let (from, to) = state.cursor.char_range().map_or((end, end), |range| {
        let [a, b] = range.sorted_cursors();
        (usize::from(a.index).min(end), usize::from(b.index).min(end))
    });
    let byte = |chars: usize| {
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(i, _)| i)
    };
    let out = format!("{}{variable}{}", &text[..byte(from)], &text[byte(to)..]);
    let cursor = CCursor::new(from + variable.chars().count());
    state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
    state.store(ctx, prompt_id());
    ctx.memory_mut(|m| m.request_focus(prompt_id()));
    out
}

fn model_row(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &str,
    info: &ReviewSettingsInfo,
) {
    let settings = &info.settings;
    let models = review_models(s);
    kit::small_label(ui, t, s_t("repo_review_model"));
    let own = (settings.model.source == Source::Settings)
        .then_some(&settings.model)
        .and_then(|m| {
            let model = m.model.as_deref()?;
            let entry = stored_model(&models, Some(model), m.backend_id.as_deref());
            Some((
                entry.map_or_else(
                    || format!("{}/{model}", m.backend_id.as_deref().unwrap_or("")),
                    model_value,
                ),
                entry.is_some(),
                model.to_owned(),
            ))
        });
    let repo_model = &settings.without_user.model;
    let repo_label = repo_model.model.as_deref().map(|model| {
        stored_model(&models, Some(model), repo_model.backend_id.as_deref())
            .map_or_else(|| model.to_owned(), model_label)
    });
    let default = match repo_label {
        Some(model) => tf(
            "settings",
            "repo_review_model_default_repo",
            &[("model", &model)],
        ),
        None => s_t("repo_review_model_default").to_owned(),
    };
    let mut options = vec![(String::new(), default)];
    if let Some((value, false, model)) = &own {
        let label = tf(
            "settings",
            "repo_review_model_unlisted",
            &[("model", model)],
        );
        options.push((value.clone(), label));
    }
    options.extend(models.iter().map(|m| (model_value(m), model_label(m))));
    let current = own.as_ref().map_or("", |(v, ..)| v.as_str());
    let width = ui.available_width();
    let id = Id::unique("repo-review-model");
    let trigger = ui.next_auto_id();
    let picked = searchable::select(ui, t, id, current, &options, width);
    crate::views::settings::a11y::label(ui.ctx(), trigger, s_t("repo_review_model"));
    if let Some(value) = picked {
        let choice = models.iter().find(|m| model_value(m) == value);
        // The unlisted entry for the stored model: nothing to change.
        if value.is_empty() || choice.is_some() {
            crate::review_state::write_settings(
                s,
                repo,
                ReviewCmd::SetModel {
                    repo_id: repo.to_owned(),
                    model: choice.map(|m| m.id.clone()),
                    backend_id: choice.map(|m| provider_of(m).to_owned()),
                },
            );
        }
    }
    kit::hint(
        ui,
        t,
        s_t(match settings.model.source {
            Source::Settings => "repo_review_model_source_settings",
            Source::Repo => "repo_review_model_source_repo",
            Source::Default | Source::Request => "repo_review_model_source_default",
        }),
    );
    if let Some(issue) = &info.model_issue {
        kit::error(
            ui,
            t,
            &issue_text(issue, settings.model.backend_id.is_none()),
        );
    }
}

fn permissions(ui: &mut Ui, t: &ThemeTokens) {
    kit::small_label(ui, t, s_t("repo_review_permissions"));
    kit::text(
        ui,
        s_t("repo_review_permission_review"),
        13.0,
        crate::theme::fonts::Weight::Regular,
        t.c.text_primary,
    );
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
