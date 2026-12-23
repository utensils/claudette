//! The New Factory setup sheet:
//! Goal / Plan / Guardrails, with the recipe source, a recipe picker
//! (repo default, app templates, built-ins), worker limit, budget,
//! delivery mode, standing permissions (incl. auto-approve) and live
//! recipe validation. "Start factory" creates it and sends the lead its brief;
//! "Save as draft" creates it paused (see `backend::factory`).

use super::{act, para};
use crate::backend::factory::FactoryCmd;
use crate::factory_state::{FactoryAction, SetupSheet};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Button, label, radius, segmented, text, text_font};
use crate::views::settings::widgets;
use claudette::model::DeliveryMode;
use egui::{Context, Id, Key, Sense, Ui, vec2};

mod plan;

fn tr(key: &'static str) -> &'static str {
    crate::i18n::t("factoryStart", key)
}
fn form(key: &'static str) -> &'static str {
    crate::i18n::t("factory", key)
}

pub fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    super::harness::publish(ctx, s);
    let Some(mut sheet) = s.factory.setup.take() else {
        return;
    };
    let mut close = false;
    let mut submit = None;
    let mut prompts_ok = true;
    let (width, height) = crate::ui::modal::bounds(ctx, 640.);
    let small = height < 410.;
    let vpad = if small { 10 } else { 16 };
    let id = Id::unique("factory-setup-sheet");
    let modal = crate::ui::modal::new(id)
        .area(crate::ui::modal::area(id).default_size(vec2(width, height)))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(
            egui::Frame::NONE
                .fill(t.c.app_bg)
                .stroke(egui::Stroke::new(1., t.c.sidebar_border))
                .inner_margin(egui::Margin::symmetric(20, vpad))
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(ctx, |ui| {
            let inner_width = (width - 42.).max(1.);
            ui.set_width(inner_width);
            ui.set_max_height(height - 2. - 2. * f32::from(vpad));
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            label(
                ui,
                text_font(tr("title"), sans(16., Weight::SemiBold), t.c.text_primary),
            );
            ui.add_space(if small { 6. } else { 16. });
            if sheet.submitting {
                ui.disable();
            }
            step_strip(ui, t, &mut sheet);
            ui.add_space(if small { 6. } else { 12. });
            let p = ui.cursor().top();
            ui.painter().hline(
                ui.max_rect().x_range(),
                p,
                egui::Stroke::new(1., t.c.divider),
            );
            ui.add_space(if small { 8. } else { 16. });
            let step = sheet.step;
            let mut next = false;
            let mut body = egui::ScrollArea::vertical()
                .id_salt(("factory-setup-step", step))
                .max_height((ui.available_height() - 45.).max(1.))
                .auto_shrink([false, true]);
            if sheet.focus_name
                || ui.data_mut(|d| d.remove_temp::<usize>(id.with("scroll_reset"))) == Some(step)
            {
                body = body.vertical_scroll_offset(0.);
            }
            body.show(ui, |ui| {
                ui.set_width(inner_width - if small { 6. } else { 0. });
                match step {
                    0 => next = goal_step(ui, s, t, &mut sheet),
                    1 => next = plan::show(ui, t, &mut sheet),
                    _ => {
                        guardrails_step(ui, t, &mut sheet, s.factory.prompts.catalog("setup"));
                        if let (Some(repo), Some(recipe)) =
                            (sheet.repo_id.as_deref(), sheet.effective_recipe())
                            && (sheet.recipe.is_some() || sheet.show_recipe)
                        {
                            let (ok, cmd) = super::live_controls::prompt_tools(
                                ui,
                                t,
                                &mut s.factory.prompts,
                                crate::factory_state::prompts::Scope::Setup(repo),
                                recipe,
                            );
                            prompts_ok = ok;
                            if let Some(cmd) = cmd {
                                act(s, FactoryAction::Run(cmd));
                            }
                        }
                    }
                }
                if let Some(e) = &sheet.error {
                    ui.add_space(6.);
                    para(ui, e, Type::Caption, t.c.status_stopped);
                }
                if step == 2 || sheet.validation_step == Some(step) {
                    for (index, message) in sheet.problems() {
                        if index == step {
                            ui.add_space(6.);
                            para(ui, message, Type::Caption, t.c.status_stopped);
                        }
                    }
                }
            });
            ui.add_space(12.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                let back = if step == 0 {
                    crate::i18n::t("common", "cancel")
                } else {
                    tr("back")
                };
                if Button::new(back)
                    .enabled(!sheet.submitting)
                    .show(ui, t)
                    .clicked()
                {
                    if step == 0 {
                        close = true
                    } else {
                        sheet.step -= 1;
                    }
                }
                crate::ui::modal::actions(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.;
                    if step < 2 {
                        let word = tr(if step == 0 {
                            "step.plan"
                        } else {
                            "step.guardrails"
                        });
                        let caption = crate::i18n::tf("factoryStart", "next", &[("step", &word)]);
                        next |= Button::primary(&caption)
                            .enabled(sheet.repo_id.is_some())
                            .show(ui, t)
                            .clicked();
                    } else {
                        let ready = prompts_ok
                            && !sheet.submitting
                            && sheet.effective_recipe().is_some()
                            && sheet.problems().is_empty();
                        let caption = if sheet.submitting {
                            crate::i18n::t("factory", "create.creating")
                        } else {
                            tr("save_draft")
                        };
                        if Button::new(caption).enabled(ready).show(ui, t).clicked() {
                            submit = Some(false);
                        }
                        if Button::primary(tr("start"))
                            .enabled(ready)
                            .show(ui, t)
                            .on_hover_text("Create it and send the lead its first brief.")
                            .clicked()
                        {
                            submit = Some(true);
                        }
                    }
                });
            });
            if next && step < 2 {
                if sheet.problems().iter().any(|(idx, _)| *idx == step) {
                    sheet.validation_step = Some(step);
                } else {
                    sheet.step = step + 1;
                }
            }
            if step != sheet.step {
                sheet.validation_step = None;
                sheet.error = None;
                ui.data_mut(|d| d.insert_temp(id.with("scroll_reset"), sheet.step));
            }
        });
    if modal.should_close() && !sheet.submitting {
        close = true;
    }
    if let Some(start) = submit {
        match sheet.to_input(start) {
            Ok(input) => {
                s.factory.setup = Some(sheet);
                act(s, FactoryAction::Run(FactoryCmd::Create(Box::new(input))));
                return;
            }
            Err((step, msg)) => {
                sheet.step = step;
                sheet.error = Some(msg);
            }
        }
    }
    if !close {
        s.factory.setup = Some(sheet);
    }
}

fn step_strip(ui: &mut Ui, t: &ThemeTokens, sheet: &mut SetupSheet) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.;
        for (i, key) in ["step.goal", "step.plan", "step.guardrails"]
            .into_iter()
            .enumerate()
        {
            let done = i < sheet.step;
            let current = i == sheet.step;
            let name = tr(key);
            let font = sans(
                13.,
                if current {
                    Weight::SemiBold
                } else {
                    Weight::Regular
                },
            );
            let color = if current {
                t.c.text_primary
            } else {
                t.c.text_muted
            };
            let width = ui
                .painter()
                .layout_no_wrap(name.to_string(), font.clone(), color)
                .size()
                .x;
            let (r, resp) = ui.allocate_exact_size(
                vec2(width + 26., 20.),
                if done { Sense::click() } else { Sense::hover() },
            );
            let c = r.left_center() + vec2(9., 0.);
            let fg = if current || done {
                ui.painter().circle_filled(c, 9., color);
                t.c.app_bg
            } else {
                ui.painter()
                    .circle_stroke(c, 8.5, egui::Stroke::new(1., t.c.text_dim));
                t.c.text_dim
            };
            if done {
                crate::ui::icons::paint(
                    ui.painter(),
                    egui::Rect::from_center_size(c, vec2(12., 12.)),
                    "check",
                    fg,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    sheet.step = i;
                }
            } else {
                ui.painter().text(
                    c,
                    egui::Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    mono(11., Weight::Medium),
                    fg,
                );
            }
            ui.painter().text(
                r.left_center() + vec2(26., 0.),
                egui::Align2::LEFT_CENTER,
                name,
                font,
                color,
            );
        }
    });
}

// These fields have twice the vertical inset of Settings inputs.
fn input(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    widgets::text_field_sized(ui, t, id, buf, hint, vec2(width, 34.))
}

fn field<R>(ui: &mut Ui, t: &ThemeTokens, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    para(ui, name, Type::Caption, t.c.text_muted);
    ui.add_space(4.);
    let out = add(ui);
    ui.add_space(12.);
    out
}

fn hint(ui: &mut Ui, t: &ThemeTokens, key: &'static str) {
    ui.add_space(4.);
    para(ui, form(key), Type::Caption, t.c.text_dim);
}

fn goal_step(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, sheet: &mut SetupSheet) -> bool {
    let repos: Vec<_> = s
        .repos
        .iter()
        .map(|r| (r.id.as_str(), r.name.as_str()))
        .collect();
    let selected = sheet.repo_id.as_deref().unwrap_or("");
    let repo_name = repos
        .iter()
        .find(|(id, _)| *id == selected)
        .map(|r| r.1)
        .unwrap_or(crate::i18n::t("factory", "create.error_no_project"));
    let mut context = repo_name.to_string();
    if let Some(cs) = sheet.source_chat_session_id.as_ref()
        && let Some(chat) = s.sessions.values().flatten().find(|chat| &chat.id == cs)
    {
        context.push_str(" · ");
        context.push_str(&crate::i18n::tf(
            "factoryStart",
            "from_chat",
            &[("title", &chat.name)],
        ));
    }
    para(ui, context, Type::Caption, t.c.text_muted);
    ui.add_space(12.);
    let w = ui.available_width();
    let project = field(ui, t, form("create.project"), |ui| {
        widgets::select_sized(
            ui,
            t,
            Id::unique("setup-project"),
            selected,
            &repos,
            vec2(w, 34.),
        )
    });
    if let Some(id) = project
        && id != selected
    {
        let id = id.to_owned();
        sheet.repo_id = Some(id.clone());
        sheet.recipe = None;
        sheet.recipe_label = None;
        sheet.show_recipe = false;
        sheet.integration_branch.clear();
        if sheet
            .defaults
            .data
            .as_ref()
            .is_some_and(|d| d.max_workers.to_string() == sheet.max_workers)
        {
            sheet.max_workers.clear();
        }
        sheet.defaults = Default::default();
        sheet.defaults.loading = true;
        s.send(crate::backend::Command::Factory(FactoryCmd::LoadSetup {
            repo_id: id,
        }));
    }
    let next = field(ui, t, form("create.name"), |ui| {
        let r = input(ui, t, Id::unique("setup-name"), &mut sheet.name, "", w);
        if std::mem::take(&mut sheet.focus_name) {
            r.request_focus();
        }
        hint(ui, t, "create.name_hint");
        r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
    });
    field(ui, t, form("create.goal"), |ui| {
        widgets::text_area(
            ui,
            t,
            Id::unique("setup-goal"),
            &mut sheet.goal,
            4,
            false,
            "",
        );
        hint(ui, t, "create.goal_hint");
    });
    next
}

fn guardrails_step(
    ui: &mut Ui,
    t: &ThemeTokens,
    sheet: &mut SetupSheet,
    catalog: crate::factory_state::prompts::Catalog<'_>,
) {
    ui.spacing_mut().item_spacing.x = 12.;
    ui.columns(2, |cols| {
        field(&mut cols[0], t, form("create.workers"), |ui| {
            super::recipe_view::stepper(ui, t, &mut sheet.max_workers, Id::unique("setup-workers"));
            hint(ui, t, "create.workers_hint");
        });
        field(&mut cols[1], t, form("create.budget"), |ui| {
            input(
                ui,
                t,
                Id::unique("setup-budget"),
                &mut sheet.budget,
                "",
                ui.available_width(),
            );
            hint(ui, t, "create.budget_hint");
        });
    });
    field(ui, t, form("create.delivery"), |ui| {
        let modes = [
            (DeliveryMode::PerTaskPr, form("create.delivery_per_task_pr")),
            (
                DeliveryMode::IntegrationBranch,
                form("create.delivery_integration_branch"),
            ),
        ];
        let required = modes
            .iter()
            .map(|(_, name)| {
                ui.painter()
                    .layout_no_wrap((*name).into(), Type::BodyStrong.font(), t.c.text_primary)
                    .size()
                    .x
                    + 28.
            })
            .sum::<f32>();
        if ui.available_width() >= required {
            segmented(ui, t, &mut sheet.delivery, &modes);
        } else {
            for (mode, name) in modes {
                ui.radio_value(&mut sheet.delivery, mode, name);
            }
        }
        let integration = sheet.delivery == DeliveryMode::IntegrationBranch;
        hint(
            ui,
            t,
            if integration {
                "create.delivery_integration_branch_hint"
            } else {
                "create.delivery_per_task_pr_hint"
            },
        );
        if integration {
            ui.add_space(8.);
            label(
                ui,
                text(
                    form("create.integration_branch"),
                    Type::Micro,
                    t.c.text_muted,
                ),
            );
            ui.add_space(4.);
            input(
                ui,
                t,
                Id::unique("setup-branch"),
                &mut sheet.integration_branch,
                form("create.integration_branch_placeholder"),
                ui.available_width(),
            );
            hint(ui, t, "create.integration_branch_hint");
        }
    });
    super::recipe_view::permissions_editor(ui, t, &mut sheet.permissions, sheet.delivery);
    ui.add_space(6.);
    egui::Frame::NONE
        .fill(t.c.chat_input_bg)
        .stroke(egui::Stroke::new(1., t.c.divider))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .corner_radius(radius(t.radii.md))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            recipe_section(ui, t, sheet, catalog);
        });
}

fn recipe_section(
    ui: &mut Ui,
    t: &ThemeTokens,
    sheet: &mut SetupSheet,
    catalog: crate::factory_state::prompts::Catalog<'_>,
) {
    label(
        ui,
        text(form("create.recipe"), Type::Caption, t.c.text_muted),
    );
    ui.add_space(4.);
    let Some(defaults) = sheet.defaults.data.as_ref() else {
        match &sheet.defaults.error {
            Some(e) => para(
                ui,
                crate::i18n::tf("factory", "create.recipe_error", &[("message", e)]),
                Type::Caption,
                t.c.status_stopped,
            ),
            None => para(
                ui,
                form("create.recipe_loading"),
                Type::Caption,
                t.c.text_muted,
            ),
        };
        return;
    };
    let current = sheet.recipe.as_ref().unwrap_or(&defaults.recipe);
    let source = sheet
        .recipe_label
        .as_deref()
        .unwrap_or_else(|| defaults.source.label());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8., 4.);
        let count = current.roles.len();
        label(
            ui,
            text(
                crate::i18n::tf(
                    "factoryStart",
                    "recipe_line",
                    &[("source", &source), ("count", &count)],
                ),
                Type::Caption,
                t.c.text_primary,
            ),
        );
        let toggle = if sheet.show_recipe {
            crate::i18n::t("factoryRecipe", "modal.hide")
        } else {
            crate::i18n::t("factoryRecipe", "modal.customize")
        };
        if Button::new(toggle).small().show(ui, t).clicked() {
            sheet.show_recipe = !sheet.show_recipe;
        }
    });
    if sheet.show_recipe {
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6., 6.);
            if Button::ghost(defaults.source.label())
                .small()
                .show(ui, t)
                .clicked()
            {
                sheet.recipe = None;
                sheet.recipe_label = None;
            }
            for tpl in defaults.templates.iter().chain(defaults.builtin.iter()) {
                if Button::ghost(&tpl.name).small().show(ui, t).clicked() {
                    sheet.recipe = Some(tpl.recipe.clone());
                    sheet.recipe_label = Some(tpl.name.clone());
                }
            }
        });
        ui.add_space(6.);
        let mut edited = sheet
            .recipe
            .clone()
            .unwrap_or_else(|| defaults.recipe.clone());
        let lines = claudette::factory::review_rounds::review_loop_lines(&edited);
        if super::recipe_view::recipe_editor(ui, t, &mut edited, "setup", false, &lines, catalog) {
            sheet.recipe = Some(edited);
            sheet.recipe_label = Some("Customized".into());
        }
        if sheet.recipe.is_some() {
            para(
                ui,
                crate::i18n::t("factoryRecipe", "modal.edited"),
                Type::Caption,
                t.c.text_muted,
            );
        }
    }
}
