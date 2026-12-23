//! Live-orchestrator controls on the factory frame: Link PR (an
//! integration-branch factory's PR, `factory_link_pr`) and the Recipe tab's
//! prompt preview (what an agent in a role would be sent for a sample task,
//! `preview_factory_prompt`).

use egui::{Id, ScrollArea, Ui};

use claudette::model::{Factory, Recipe, RoleKind};

use crate::backend::factory::FactoryCmd;
use crate::factory_state::{
    FactoryAction,
    prompts::{Editors, Scope},
};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::primitives::{Button, label, text_font};
use crate::views::text_input;

use super::{act, para};

/// Whether a pasted PR link is one the core accepts.
pub fn pr_url_ok(url: &str) -> bool {
    claudette::factory::orchestration::is_acceptable_pr_url(url.trim())
}

/// "Link PR…" next to the integration branch, then an inline URL field.
pub fn link_pr(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, f: &Factory) {
    let Some(mut url) = s.factory.link_pr.remove(&f.id) else {
        let label = if f.pr_url.is_some() {
            "Change PR…"
        } else {
            "Link PR…"
        };
        if Button::ghost(label).small().show(ui, t).clicked() {
            s.factory
                .link_pr
                .insert(f.id.clone(), f.pr_url.clone().unwrap_or_default());
        }
        return;
    };
    text_input(
        ui,
        t,
        &mut url,
        "https://github.com/org/repo/pull/123",
        Id::unique(("factory-link-pr", &f.id)),
        (ui.available_width() - 128.).clamp(72., 260.),
    );
    let ok = pr_url_ok(&url);
    if Button::new("Link")
        .small()
        .enabled(ok)
        .show(ui, t)
        .on_disabled_hover_text("Paste the PR's web address.")
        .clicked()
    {
        act(
            s,
            FactoryAction::Run(FactoryCmd::LinkPr {
                factory_id: f.id.clone(),
                pr_url: url.trim().to_string(),
            }),
        );
        return;
    }
    if Button::ghost(crate::i18n::t("factory", "common.cancel"))
        .small()
        .show(ui, t)
        .clicked()
    {
        return;
    }
    s.factory.link_pr.insert(f.id.clone(), url);
}

/// The same editor is used for project setup, live changes and app templates.
/// Return the request separately so the caller never holds state across a send.
pub fn prompt_tools(
    ui: &mut Ui,
    t: &ThemeTokens,
    editors: &mut Editors,
    scope: Scope<'_>,
    recipe: &Recipe,
) -> (bool, Option<FactoryCmd>) {
    use crate::views::settings::widgets::select;
    use claudette::factory::templates::{PromptField, PromptProblemKind};
    label(
        ui,
        text_font(
            crate::i18n::t("factoryRecipe", "preview.button"),
            mono(12., Weight::SemiBold),
            t.c.text_primary,
        ),
    );
    ui.add_space(4.);
    para(
        ui,
        "What an agent would receive for a sample task, including unsaved changes.",
        Type::Caption,
        t.c.text_muted,
    );
    ui.add_space(6.);
    let id = Id::unique(("recipe-preview", scope.key()));
    let editor = editors.get(scope);
    if !recipe.roles.iter().any(|r| r.id == editor.role) {
        editor.role = recipe
            .roles
            .first()
            .map(|r| r.id.clone())
            .unwrap_or_default();
    }
    let options = recipe
        .roles
        .iter()
        .map(|r| (r.id.as_str(), r.label.as_str()))
        .collect::<Vec<_>>();
    let requested = ui.data_mut(|d| d.remove_temp::<(String, bool)>(id.with("run")));
    let mut run = requested.is_some();
    if let Some((role, merge)) = requested {
        editor.role = role;
        editor.merge = merge;
    }
    let width = ui.available_width().min(220.);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
        if let Some(next) = select(ui, t, id, &editor.role, &options, width)
            && editor.role != next
        {
            editor.role = next.to_owned();
            editor.merge = false;
        }
        if recipe
            .roles
            .iter()
            .any(|r| r.id == editor.role && r.kind == RoleKind::Review && r.merge.is_some())
        {
            ui.checkbox(
                &mut editor.merge,
                crate::i18n::t("factoryRecipe", "preview.button_merge"),
            );
        } else {
            editor.merge = false;
        }
        editor.selection_changed();
        let waiting = editor.rendering();
        run |= Button::new(if waiting {
            crate::i18n::t("factoryRecipe", "preview.loading")
        } else {
            crate::i18n::t("factoryRecipe", "preview.button")
        })
        .small()
        .enabled(!waiting && !editor.role.is_empty())
        .show(ui, t)
        .clicked();
    });
    let cmd = editors.update(scope, recipe, run, std::time::Instant::now());
    let editor = editors.get(scope);
    if let Some(wait) = editor.delay() {
        ui.ctx().request_repaint_after(wait);
    }
    ui.add_space(6.);
    let warning = |ui: &mut Ui, body: &str| {
        para(ui, body, Type::Caption, t.c.accent_warning);
    };
    match &editor.result {
        None => {
            para(ui, "Checking prompts…", Type::Caption, t.c.text_muted);
        }
        Some(Err(e)) => warning(ui, e),
        Some(Ok(r)) => {
            for p in &r.problems {
                let field = match p.field {
                    PromptField::Merge => "merge prompt",
                    PromptField::Prompt => "prompt",
                    PromptField::Reviewer => "reviewer prompt",
                };
                let kind = match p.issue {
                    PromptProblemKind::UnknownSkill => "skill",
                    PromptProblemKind::UnknownCommand => "command",
                };
                warning(
                    ui,
                    &format!("{} · {field} · Unknown {kind} “{}”", p.role, p.name),
                );
            }
            for note in &r.warnings {
                warning(ui, note);
            }
            output(ui, t, id, editor);
        }
    }
    (editor.ready(), cmd)
}

/// A local button at the end of a role or merge step. The shared panel
/// consumes this selection after the role borrow ends, in the same frame.
pub(super) fn inline_preview(
    ui: &mut Ui,
    t: &ThemeTokens,
    catalog: crate::factory_state::prompts::Catalog<'_>,
    key: &str,
    role: &str,
    merge: bool,
) {
    let current = catalog
        .editor
        .filter(|e| e.role == role && e.merge == merge);
    let waiting = current.is_some_and(|e| e.rendering());
    let caption = crate::i18n::t(
        "factoryRecipe",
        if waiting {
            "preview.loading"
        } else if merge {
            "preview.button_merge"
        } else {
            "preview.button"
        },
    );
    let id = Id::unique(("recipe-preview", key));
    if Button::new(caption).enabled(!waiting).show(ui, t).clicked() {
        ui.data_mut(|d| d.insert_temp(id.with("run"), (role.to_string(), merge)));
    }
    if let Some(e) = current {
        output(ui, t, id.with((role, merge)), e);
    }
}

fn failure(key: &'static str, error: &str) -> String {
    crate::i18n::tf("factoryRecipe", key, &[("message", &error)])
}

fn output(ui: &mut Ui, t: &ThemeTokens, id: Id, editor: &crate::factory_state::prompts::Editor) {
    let Some(result) = &editor.result else { return };
    let r = match result {
        Ok(r) => r,
        Err(e) => {
            let failed = failure("editor.catalog_error", e);
            para(ui, failed, Type::Caption, t.c.accent_warning);
            return;
        }
    };
    let Some(result) = &r.preview else { return };
    let warning = |ui: &mut Ui, body: &str| {
        egui::Frame::NONE
            .fill(t.c.accent_warning.gamma_multiply(0.09))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .corner_radius(5.)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                para(ui, body, Type::Caption, t.c.accent_warning);
            });
    };
    ui.add_space(8.);
    match result {
        Err(e) => warning(ui, &failure("preview.error", e)),
        Ok(value) => {
            if !value.unknown_vars.is_empty() {
                warning(
                    ui,
                    &crate::i18n::tf(
                        "factoryRecipe",
                        "preview.unknown_vars",
                        &[("names", &value.unknown_vars.join(", "))],
                    ),
                );
                ui.add_space(6.);
            }
            egui::Frame::NONE
                .fill(t.c.chat_input_bg)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .corner_radius(5.)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::vertical()
                        .id_salt(id.with("output"))
                        .min_scrolled_height(180.)
                        .max_height(260.)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(text_font(
                                    &value.text,
                                    mono(11.5, Weight::Regular),
                                    t.c.text_primary,
                                ))
                                .wrap()
                                .selectable(true),
                            );
                        });
                });
        }
    }
}
