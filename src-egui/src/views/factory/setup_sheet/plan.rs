//! Editable initial tasks and the project-specific Plan sidebar.
use super::{Button, Id, SetupSheet, ThemeTokens, Type, Ui, para, tr};
use crate::ui::primitives::{icon_button, radius, text};
use claudette::model::{DeliveryMode, TaskRisk};
use egui::{Frame, Margin, Stroke, vec2};

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, sheet: &mut SetupSheet) -> bool {
    para(ui, tr("plan.helper"), Type::Body, t.c.text_muted);
    ui.add_space(16.0);
    // Stack before row controls
    // could squeeze the task title to a few pixels.
    let width = ui.available_width();
    if width >= 554.0 {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.;
            ui.vertical(|ui| {
                ui.set_width(width - 256.);
                tasks(ui, t, sheet);
            });
            ui.vertical(|ui| {
                ui.set_width(240.);
                summary(ui, t, sheet)
            })
            .inner
        })
        .inner
    } else {
        tasks(ui, t, sheet);
        ui.add_space(12.);
        summary(ui, t, sheet)
    }
}

fn tasks(ui: &mut Ui, t: &ThemeTokens, sheet: &mut SetupSheet) {
    let n = sheet.tasks.len();
    let mut remove = None;
    let mut swap = None;
    for (i, task) in sheet.tasks.iter_mut().enumerate() {
        ui.push_id(("factory-task", i), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                ui.add_sized(
                    vec2(20., 26.),
                    egui::Label::new(text((i + 1).to_string(), Type::Meta, t.c.text_dim)),
                );
                let width = ui.available_width() - 28.;
                super::input(
                    ui,
                    t,
                    Id::unique(("setup-task", i)),
                    &mut task.title,
                    &crate::i18n::tf("factoryStart", "plan.task_title", &[("n", &(i + 1))]),
                    width,
                );
                if icon_button(
                    ui,
                    t,
                    "remove",
                    &crate::i18n::tf("factoryStart", "plan.remove", &[("n", &(i + 1))]),
                    false,
                )
                .clicked()
                {
                    remove = Some(i);
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                ui.add_space(20.);
                let risky = task.risk == Some(TaskRisk::Risky);
                let mark = ui.selectable_label(risky, tr("plan.risky"));
                let n_label = |key| crate::i18n::tf("factoryStart", key, &[("n", &(i + 1))]);
                super::super::relabel(&mark, n_label("plan.risky_label"));
                if mark.clicked() {
                    task.risk = Some(if risky {
                        TaskRisk::Routine
                    } else {
                        TaskRisk::Risky
                    });
                }
                let deps = &mut task.depends_on_index;
                let current = if deps.is_empty() {
                    tr("plan.after_none").to_owned()
                } else {
                    let list = deps
                        .iter()
                        .map(|j| (j + 1).to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    crate::i18n::tf("factoryStart", "plan.after_many", &[("list", &list)])
                };
                let width = (ui.available_width() - 58.).clamp(82., 144.);
                let after = egui::ComboBox::from_id_salt("depends-on")
                    .selected_text(&current)
                    .width(width)
                    .truncate()
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(deps.is_empty(), tr("plan.after_none"))
                            .clicked()
                        {
                            deps.clear();
                        }
                        if deps.len() > 1 {
                            ui.label(&current);
                        }
                        for j in 0..n {
                            if j == i {
                                continue;
                            }
                            let label = crate::i18n::tf(
                                "factoryStart",
                                "plan.after_task",
                                &[("n", &(j + 1))],
                            );
                            if ui.selectable_label(deps.as_slice() == [j], label).clicked() {
                                *deps = vec![j];
                            }
                        }
                    });
                super::super::relabel(&after.response, n_label("plan.after_label"));
                if i > 0
                    && icon_button(
                        ui,
                        t,
                        "chevron-up",
                        &crate::i18n::tf("factoryStart", "plan.move_up", &[("n", &(i + 1))]),
                        false,
                    )
                    .clicked()
                {
                    swap = Some((i, i - 1));
                }
                if i + 1 < n
                    && icon_button(
                        ui,
                        t,
                        "chevron-down",
                        &crate::i18n::tf("factoryStart", "plan.move_down", &[("n", &(i + 1))]),
                        false,
                    )
                    .clicked()
                {
                    swap = Some((i, i + 1));
                }
            });
            ui.add_space(6.);
        });
    }
    if let Some((a, b)) = swap {
        sheet.move_task(a, b);
    }
    if let Some(i) = remove {
        sheet.remove_task(i);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        let add = tr("plan.add");
        let button_w = ui
            .painter()
            .layout_no_wrap(add.into(), Type::Caption.font(), t.c.text_primary)
            .size()
            .x
            + 24.;
        let r = super::input(
            ui,
            t,
            Id::unique("setup-add"),
            &mut sheet.new_task,
            tr("plan.add_placeholder"),
            (ui.available_width() - button_w).max(80.),
        );
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let title = sheet.new_task.trim();
        if (Button::ghost(add)
            .small()
            .enabled(!title.is_empty())
            .show(ui, t)
            .clicked()
            || enter)
            && !title.is_empty()
        {
            sheet.tasks.push(crate::factory_state::DraftTask {
                title: title.to_owned(),
                ..Default::default()
            });
            sheet.new_task.clear();
            if enter {
                r.request_focus();
            }
        }
    });
}

fn summary(ui: &mut Ui, t: &ThemeTokens, sheet: &mut SetupSheet) -> bool {
    let panel = Frame::NONE
        .stroke(Stroke::new(1., t.c.divider))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::same(12));
    panel.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        para(ui, tr("plan.estimate"), Type::Caption, t.c.text_muted);
        ui.add_space(4.);
        let workers = sheet.workers().unwrap_or(1);
        if let Some(e) = sheet.estimate() {
            let low = e.low_usd.round();
            let high = e.high_usd.round();
            let range = crate::i18n::tf(
                "factoryStart",
                "plan.estimate_cost",
                &[("low", &format!("${low}")), ("high", &format!("${high}"))],
            );
            para(ui, range, Type::BodyStrong, t.c.text_primary);
            let hours = format!("{}–{}", e.low_hours.round(), e.high_hours.round());
            let detail = crate::i18n::tf(
                "factoryStart",
                "plan.estimate_detail",
                &[
                    ("hours", &hours),
                    ("workers", &workers),
                    ("count", &e.sample_runs),
                ],
            );
            para(ui, detail, Type::Caption, t.c.text_muted);
        } else {
            para(
                ui,
                tr(if sheet.defaults.loading {
                    "plan.estimate_loading"
                } else {
                    "plan.estimate_none"
                }),
                Type::Caption,
                t.c.text_muted,
            );
        }
    });
    ui.add_space(12.);
    panel
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            para(ui, tr("plan.ask_before"), Type::Caption, t.c.text_muted);
            ui.add_space(4.);
            let integration = sheet.delivery == DeliveryMode::IntegrationBranch;
            let mut bullet = |key| {
                para(
                    ui,
                    format!("•  {}", tr(key)),
                    Type::Caption,
                    t.c.text_primary,
                );
            };
            if !sheet.permissions.merge_after_approval {
                bullet(if integration {
                    "plan.ask_merging_integration"
                } else {
                    "plan.ask_merging"
                });
            }
            if !sheet.permissions.mark_ready {
                bullet(if integration {
                    "plan.ask_mark_ready_integration"
                } else {
                    "plan.ask_mark_ready"
                });
            }
            bullet("plan.ask_risky");
            ui.add_space(4.);
            ui.add(
                egui::Label::new(
                    text(
                        tr("plan.change_in_guardrails"),
                        Type::Caption,
                        t.c.text_primary,
                    )
                    .underline(),
                )
                .wrap()
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        })
        .inner
}
