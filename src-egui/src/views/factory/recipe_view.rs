//! The Recipe tab: guardrails (worker limit,
//! budget, standing permissions incl. auto-approve), every role with its
//! agents, permission and timeout, the lead guidance, live validation
//! (`validate_recipe`), templates, and Save (`update_factory_settings`).

mod prompts;
mod session;
mod templates;
use egui::{Frame, Id, Margin, Ui};
use session::{Save, Session};
use templates::templates_bar;

use claudette::factory::recipe::validate_recipe;
use claudette::factory::review_rounds::review_loop_lines;
use claudette::model::{
    DeliveryMode, FactoryPermissions, FactoryStatus, Recipe, RecipeAgent, RecipeRole, RoleKind,
};

use crate::backend::Command;
use crate::backend::factory::FactoryCmd;
use crate::factory_state::{FactoryAction, RecipeDraft};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::primitives::{Button, label, segmented, text};
use crate::views::{Cx, text_input};

use super::{act, chip, meta, model, para, text_area};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, factory_id: &str) {
    super::harness::publish(ui.ctx(), s);
    let t = cx.t;
    let Some(snap) = s.factory.snapshot(factory_id).cloned() else {
        super::loading_or_error(ui, t, s, factory_id);
        return;
    };
    let f = &snap.factory;
    let read_only = f.status == FactoryStatus::Archived;
    let mut d = s
        .factory
        .recipe_drafts
        .remove(factory_id)
        .unwrap_or_else(|| RecipeDraft::from_factory(f));
    let mut save = None;
    let session_id = Id::unique(("recipe-session", factory_id));
    let mut session = Session::at(
        ui.data(|x| x.get_temp(session_id)),
        ui.ctx().cumulative_frame_nr(),
        d.recipe != d.base && d.recipe != f.recipe,
    );
    session.settle(d.dirty(f), s.factory.refused.contains_key(factory_id));
    let saving = session.save == Save::Saving;
    let locked = read_only || saving;
    // A wide modal over the tab it was opened from (`RecipeDrawer`).
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let width = 640.0_f32.min(screen.width() - 32.0);
    let height = (screen.height() * 0.8).min(screen.height() - 32.0);
    let ask_id = Id::unique(("recipe-discard-close", factory_id));
    let mut asking = ctx.data(|x| x.get_temp::<bool>(ask_id)).unwrap_or(false);
    let mut close = false;
    let mut discard = false;
    // Where the recipe came from is not stored with the factory: say so when
    // it still equals what a new factory here would start from.
    let asked_id = Id::unique(("recipe-origin-asked", factory_id));
    if !ctx.data(|x| x.get_temp::<bool>(asked_id)).unwrap_or(false) {
        ctx.data_mut(|x| x.insert_temp(asked_id, true));
        s.send(Command::Factory(FactoryCmd::LoadSetup {
            repo_id: f.repository_id.clone(),
        }));
    }
    let origin = s
        .factory
        .repo_recipes
        .get(&f.repository_id)
        .map(|(recipe, source)| {
            use crate::backend::factory::RecipeSource;
            let key = match source {
                _ if *recipe != d.base => "drawer.origin_custom",
                RecipeSource::Repo => "drawer.origin_repo",
                RecipeSource::Template => "drawer.origin_template",
                RecipeSource::Default => "drawer.origin_default",
            };
            crate::i18n::t("factoryRecipe", key)
        });
    let modal = crate::ui::modal::new(Id::unique(("recipe-modal", factory_id)))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(crate::ui::modal::frame(t).inner_margin(Margin::ZERO))
        .show(&ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            let top = ui.cursor().top();
            Frame::NONE
                .inner_margin(Margin::symmetric(20, 16))
                .show(ui, |ui| {
                    ui.set_width(width - 40.0);
                    let title =
                        crate::i18n::tf("factoryRecipe", "drawer.title", &[("name", &f.name)]);
                    label(ui, text(title, Type::Title, t.c.text_primary));
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(width - 40.0 - 40.0);
                            super::hint(
                                ui,
                                t,
                                crate::i18n::t("factoryRecipe", "drawer.applies_later"),
                            );
                            if let Some(origin) = origin {
                                ui.add_space(4.0);
                                super::hint(ui, t, origin);
                            }
                        });
                        if crate::ui::primitives::icon_button(
                            ui,
                            t,
                            "close",
                            crate::i18n::t("factoryRecipe", "drawer.close"),
                            false,
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });
                });
            crate::ui::primitives::divider(ui, t.c.divider);
            // Header and footer stay; the body takes the rest.
            let foot = 70.0;
            let body = (height - (ui.cursor().top() - top) - foot).max(80.0);
            egui::ScrollArea::vertical()
                .id_salt(("recipe-body", factory_id))
                .max_height(body)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::NONE
                        .inner_margin(Margin::symmetric(20, 16))
                        .show(ui, |ui| {
                            ui.set_width(width - 40.0);
                            if session.restored {
                                super::hint(
                                    ui,
                                    t,
                                    crate::i18n::t("factoryRecipe", "drawer.restored"),
                                );
                            }
                            if read_only {
                                ui.add_space(8.0);
                                para(
                                    ui,
                                    crate::i18n::t("factoryRecipe", "drawer.archived"),
                                    Type::Body,
                                    t.c.accent_warning,
                                );
                            } else if d.base != f.recipe {
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    para(
                                        ui,
                                        crate::i18n::t("factoryRecipe", "drawer.changed_elsewhere"),
                                        Type::Body,
                                        t.c.accent_warning,
                                    );
                                    if Button::new(crate::i18n::t("factoryRecipe", "drawer.reload"))
                                        .small()
                                        .show(ui, t)
                                        .clicked()
                                    {
                                        d = RecipeDraft::from_factory(f);
                                    }
                                });
                            }
                            if !locked {
                                templates_bar(ui, s, t, &mut d);
                            }
                            ui.add_space(20.0);
                            let lines = review_loop_lines(&d.recipe);
                            recipe_editor(
                                ui,
                                t,
                                &mut d.recipe,
                                factory_id,
                                locked,
                                &lines,
                                s.factory.prompts.catalog(factory_id),
                            );
                            ui.add_space(20.0);
                            guardrails(ui, t, &mut d, f.delivery_mode, locked);
                            ui.add_space(20.0);
                            let (prompts_ok, cmd) = super::live_controls::prompt_tools(
                                ui,
                                t,
                                &mut s.factory.prompts,
                                crate::factory_state::prompts::Scope::Factory(f),
                                &d.recipe,
                            );
                            if let Some(cmd) = cmd {
                                act(s, FactoryAction::Run(cmd));
                            }
                            ui.data_mut(|x| {
                                x.insert_temp(Id::unique("recipe-prompts-ok"), prompts_ok)
                            });
                            super::refused(ui, t, s, factory_id);
                        });
                });
            crate::ui::primitives::divider(ui, t.c.divider);
            Frame::NONE
                .inner_margin(Margin::symmetric(20, 16))
                .show(ui, |ui| {
                    ui.set_width(width - 40.0);
                    let prompts_ok = ui
                        .data(|x| x.get_temp::<bool>(Id::unique("recipe-prompts-ok")))
                        .unwrap_or(true);
                    // Footer: status, Discard, Save.
                    let issues = validate_recipe(&d.recipe);
                    let errors = issues.iter().filter(|i| !i.is_warning()).count();
                    let patch = d.patch(f);
                    let dirty = d.dirty(f);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let status = if errors > 0 {
                            Some((
                                crate::i18n::t("factoryRecipe", "drawer.fix_issues").to_string(),
                                t.c.accent_warning,
                            ))
                        } else if let Err(e) = &patch {
                            Some((e.clone(), t.c.accent_warning))
                        } else if dirty {
                            Some((
                                crate::i18n::t("factoryRecipe", "drawer.unsaved").to_string(),
                                t.c.text_muted,
                            ))
                        } else if session.save == Save::Saved {
                            Some((
                                crate::i18n::t("factoryRecipe", "drawer.saved").to_string(),
                                t.c.text_muted,
                            ))
                        } else {
                            d.notice.clone().map(|n| (n, t.c.text_muted))
                        };
                        if let Some((line, color)) = status {
                            label(ui, text(line, Type::Caption, color));
                        }
                        if read_only {
                            ui.allocate_space(egui::vec2(1.0, 36.0));
                            return;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            use crate::ui::primitives::ButtonVariant;
                            if asking {
                                if Button::new(crate::i18n::t(
                                    "factoryRecipe",
                                    "drawer.keep_editing",
                                ))
                                .show(ui, t)
                                .clicked()
                                {
                                    asking = false;
                                }
                                if Button::new(crate::i18n::t(
                                    "factoryRecipe",
                                    "drawer.discard_close",
                                ))
                                .variant(ButtonVariant::Destructive)
                                .show(ui, t)
                                .clicked()
                                {
                                    discard = true;
                                }
                                return;
                            }
                            let save_key = if saving {
                                "drawer.saving"
                            } else {
                                "drawer.save"
                            };
                            if Button::primary(crate::i18n::t("factoryRecipe", save_key))
                                .enabled(
                                    !saving && dirty && errors == 0 && prompts_ok && patch.is_ok(),
                                )
                                .show(ui, t)
                                .clicked()
                                && let Ok(p) = &patch
                            {
                                save = Some(p.clone());
                            }
                            if Button::new(crate::i18n::t("factoryRecipe", "drawer.discard"))
                                .enabled(dirty && !saving)
                                .show(ui, t)
                                .clicked()
                            {
                                d = RecipeDraft::from_factory(f);
                            }
                        });
                    });
                });
        });
    // Escape and a click outside both ask first when there are edits.
    if close || modal.should_close() {
        if d.dirty(f) {
            asking = true;
        } else {
            discard = true;
        }
    }
    ctx.data_mut(|x| x.insert_temp(ask_id, asking && !discard));
    if discard {
        d = RecipeDraft::from_factory(f);
        ctx.data_mut(|x| x.remove::<bool>(asked_id));
        act(
            s,
            FactoryAction::SetTab {
                factory_id: factory_id.to_string(),
                tab: super::frame::tab_behind(&ctx, factory_id),
            },
        );
    }
    if let Some(patch) = save {
        session.save = Save::Saving;
        s.factory.refused.remove(factory_id);
        act(
            s,
            FactoryAction::Run(FactoryCmd::UpdateSettings {
                factory_id: factory_id.to_string(),
                patch: Box::new(patch),
            }),
        );
    }
    ctx.data_mut(|x| x.insert_temp(session_id, session));
    if !d.template_name.is_empty() || d.dirty(f) || d.notice.is_some() || d.base != f.recipe {
        s.factory.recipe_drafts.insert(factory_id.to_string(), d);
    }
}

fn heading(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    label(ui, text(s, Type::Title, t.c.text_primary));
    ui.add_space(8.0);
}

// Nested child UIs grow a wrapped row before egui can wrap the child.
// Select the direction before creating fields so a wide role cannot expand
// the scrollable pane and push the Save button out of view.
fn fields_layout(width: f32, required: f32) -> egui::Layout {
    if width >= required {
        egui::Layout::left_to_right(egui::Align::Min)
    } else {
        egui::Layout::top_down(egui::Align::Min)
    }
}

/// Worker limit, budget, delivery (read-only after creation) and the
/// standing permissions.
fn guardrails(
    ui: &mut Ui,
    t: &ThemeTokens,
    d: &mut RecipeDraft,
    delivery: DeliveryMode,
    read_only: bool,
) {
    heading(ui, t, crate::i18n::t("factoryStart", "step.guardrails"));
    ui.with_layout(fields_layout(ui.available_width(), 492.), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.vertical(|ui| {
            ui.set_width(132.);
            super::field(ui, t, crate::i18n::t("factory", "create.workers"), |ui| {
                ui.add_enabled_ui(!read_only, |ui| {
                    stepper(ui, t, &mut d.max_workers, Id::unique("recipe-workers"));
                });
            });
        });
        ui.vertical(|ui| {
            ui.set_width(160.);
            super::field(ui, t, crate::i18n::t("factory", "create.budget"), |ui| {
                ui.add_enabled_ui(!read_only, |ui| {
                    text_input(
                        ui,
                        t,
                        &mut d.budget,
                        "No budget",
                        Id::unique("recipe-budget"),
                        160.0,
                    );
                });
            });
        });
        ui.vertical(|ui| {
            ui.set_width(172.);
            super::field(ui, t, crate::i18n::t("factory", "create.delivery"), |ui| {
                label(
                    ui,
                    text(
                        match delivery {
                            DeliveryMode::PerTaskPr => {
                                crate::i18n::t("factory", "create.delivery_per_task_pr")
                            }
                            DeliveryMode::IntegrationBranch => {
                                crate::i18n::t("factory", "create.delivery_integration_branch")
                            }
                        },
                        Type::Body,
                        t.c.text_primary,
                    ),
                );
            });
        });
    });
    ui.add_enabled_ui(!read_only, |ui| {
        permissions_editor(ui, t, &mut d.permissions, delivery);
    });
}

/// The worker-limit stepper: − [n] +.
pub fn stepper(ui: &mut Ui, t: &ThemeTokens, value: &mut String, id: Id) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let n = value.trim().parse::<i64>().unwrap_or(1);
        if Button::new("\u{2212}")
            .small()
            .enabled(n > 1)
            .show(ui, t)
            .clicked()
        {
            *value = n.saturating_sub(1).max(1).to_string();
        }
        text_input(ui, t, value, "3", id, 56.0);
        if Button::new("+").small().show(ui, t).clicked() {
            *value = n.saturating_add(1).to_string();
        }
    });
}

/// The five standing permissions (all off by default).
pub fn permissions_editor(
    ui: &mut Ui,
    t: &ThemeTokens,
    p: &mut FactoryPermissions,
    delivery: DeliveryMode,
) {
    label(
        ui,
        text(
            crate::i18n::t("factory", "create.permissions"),
            Type::Caption,
            t.c.text_muted,
        ),
    );
    ui.add_space(8.0);
    para(
        ui,
        crate::i18n::t("factory", "create.permissions_hint"),
        Type::Caption,
        t.c.text_muted,
    );
    ui.add_space(8.0);
    let integration = delivery == DeliveryMode::IntegrationBranch;
    let rows: [(&str, &str, &mut bool); 5] = [
        (
            crate::i18n::t("factory", "create.perm_push_branches"),
            if integration {
                crate::i18n::t("factory", "create.perm_push_branches_integration_hint")
            } else {
                crate::i18n::t("factory", "create.perm_push_branches_hint")
            },
            &mut p.push_branches,
        ),
        (
            crate::i18n::t("factory", "create.perm_open_prs"),
            if integration {
                crate::i18n::t("factory", "create.perm_open_prs_integration_hint")
            } else {
                crate::i18n::t("factory", "create.perm_open_prs_hint")
            },
            &mut p.open_prs,
        ),
        (
            crate::i18n::t("factory", "create.perm_mark_ready"),
            if integration {
                crate::i18n::t("factory", "create.perm_mark_ready_integration_hint")
            } else {
                crate::i18n::t("factory", "create.perm_mark_ready_hint")
            },
            &mut p.mark_ready,
        ),
        (
            crate::i18n::t("factory", "create.perm_merge_after_approval"),
            if integration {
                crate::i18n::t(
                    "factory",
                    "create.perm_merge_after_approval_integration_hint",
                )
            } else {
                crate::i18n::t("factory", "create.perm_merge_after_approval_hint")
            },
            &mut p.merge_after_approval,
        ),
        (
            crate::i18n::t("factory", "create.perm_auto_approve_tasks"),
            if integration {
                crate::i18n::t("factory", "create.perm_auto_approve_tasks_integration_hint")
            } else {
                crate::i18n::t("factory", "create.perm_auto_approve_tasks_hint")
            },
            &mut p.auto_approve_tasks,
        ),
    ];
    for (name, hint, on) in rows {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            permission_box(ui, t, on, name);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                // The name toggles too, as a `label` around the box would.
                let resp = ui.add(
                    egui::Label::new(text(name, Type::Body, t.c.text_primary))
                        .wrap()
                        .sense(egui::Sense::click()),
                );
                if resp.clicked() && ui.is_enabled() {
                    *on = !*on;
                }
                para(ui, hint, Type::Caption, t.c.text_muted);
            });
        });
        ui.add_space(12.0);
    }
}

/// A native-looking 12px checkbox.
fn permission_box(ui: &mut Ui, t: &ThemeTokens, on: &mut bool, name: &str) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *on, name));
    let square = egui::Rect::from_center_size(rect.center(), egui::vec2(12.0, 12.0));
    let (fill, line) = if *on {
        (t.c.accent_primary, t.c.accent_primary)
    } else {
        (t.c.chat_input_bg, t.c.text_dim)
    };
    ui.painter().rect(
        square,
        crate::ui::primitives::radius(3.0),
        fill,
        egui::Stroke::new(1.0, line),
        egui::StrokeKind::Inside,
    );
    if *on {
        crate::ui::icons::paint(ui.painter(), square.shrink(1.0), "check", t.c.app_bg);
    }
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), square, 3.0, t);
    }
    if resp.clicked() {
        *on = !*on;
    }
}

/// `RecipeEditor`: issues, guidance, one card per role, "Add role".
/// Returns whether anything changed.
pub fn recipe_editor(
    ui: &mut Ui,
    t: &ThemeTokens,
    r: &mut Recipe,
    salt: &str,
    read_only: bool,
    loop_lines: &std::collections::BTreeMap<String, String>,
    catalog: crate::factory_state::prompts::Catalog<'_>,
) -> bool {
    let before = r.clone();
    let issues = validate_recipe(r);
    let (errors, warnings): (Vec<_>, Vec<_>) = issues.iter().partition(|i| !i.is_warning());
    if !errors.is_empty() {
        para(
            ui,
            "Fix these before saving:",
            Type::BodyStrong,
            t.c.accent_warning,
        );
        for i in &errors {
            para(
                ui,
                format!("• {}", model::recipe_issue_text(i)),
                Type::Caption,
                t.c.accent_warning,
            );
        }
        ui.add_space(8.0);
    }
    if !warnings.is_empty() {
        para(
            ui,
            crate::i18n::t("factoryStart", "recipe_warnings"),
            Type::BodyStrong,
            t.c.text_muted,
        );
        for i in &warnings {
            para(
                ui,
                format!("• {}", model::recipe_issue_text(i)),
                Type::Caption,
                t.c.text_muted,
            );
        }
        ui.add_space(8.0);
    }
    ui.add_enabled_ui(!read_only, |ui| {
        let w = ui.available_width();
        super::field(
            ui,
            t,
            crate::i18n::t("factoryRecipe", "editor.guidance"),
            |ui| {
                text_area(
                    ui,
                    t,
                    &mut r.guidance,
                    "",
                    Id::unique(("recipe-guidance", salt)),
                    3,
                    w,
                );
                super::hint(
                    ui,
                    t,
                    crate::i18n::t("factoryRecipe", "editor.guidance_hint"),
                );
            },
        );
        ui.add_space(12.0);
        let mut remove = None;
        for (i, role) in r.roles.iter_mut().enumerate() {
            if role_card(ui, t, role, (salt, i), loop_lines.get(&role.id), catalog) {
                remove = Some(i);
            }
            ui.add_space(12.0);
        }
        if let Some(i) = remove {
            r.roles.remove(i);
        }
        super::review_setup::recipe_section(ui, t, r, salt);
        add_role(ui, t, r, salt);
    });
    *r != before
}

fn kind_label(k: RoleKind) -> &'static str {
    match k {
        RoleKind::Lead => crate::i18n::t("factory", "role_kind.lead"),
        RoleKind::Implement => crate::i18n::t("factory", "role_kind.implement"),
        RoleKind::Review => crate::i18n::t("factory", "role_kind.review"),
        RoleKind::MergeReview => crate::i18n::t("factory", "role_kind.merge_review"),
        RoleKind::Fix => crate::i18n::t("factory", "tracks.role_short.fix"),
    }
}

/// `RoleEditor`. Returns true when the role should be removed.
fn role_card(
    ui: &mut Ui,
    t: &ThemeTokens,
    role: &mut RecipeRole,
    salt: (&str, usize),
    loop_line: Option<&String>,
    catalog: crate::factory_state::prompts::Catalog<'_>,
) -> bool {
    let mut remove = false;
    let w = ui.available_width();
    crate::ui::primitives::surface(ui, t, crate::ui::primitives::Level::Raised, 16.0, |ui| {
        let iw = w - 34.0;
        ui.set_width(iw);
        ui.spacing_mut().item_spacing.y = 0.0;
        let narrow = iw < 480.;
        label(
            ui,
            text(
                crate::i18n::t("factory", "create.name"),
                Type::Micro,
                t.c.text_muted,
            ),
        );
        ui.add_space(4.);
        if narrow {
            text_input(
                ui,
                t,
                &mut role.label,
                crate::i18n::t("factory", "create.name"),
                Id::unique(("role-label", salt)),
                iw,
            );
            ui.add_space(6.);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            if !narrow {
                text_input(
                    ui,
                    t,
                    &mut role.label,
                    crate::i18n::t("factory", "create.name"),
                    Id::unique(("role-label", salt)),
                    220.,
                );
            }
            chip(ui, t, kind_label(role.kind));
            let room = (ui.available_width() - 36.).max(1.);
            let g = crate::ui::primitives::truncated(
                ui,
                &role.id,
                mono(11.5, Weight::Regular),
                t.c.text_dim,
                room,
            );
            let (rect, r) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
            ui.painter().galley(rect.min, g, t.c.text_dim);
            r.on_hover_text(&role.id);
            if role.kind != RoleKind::Lead {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::primitives::icon_button(
                        ui,
                        t,
                        "delete",
                        &crate::i18n::tf("factoryRecipe", "role.remove", &[("role", &(role.id))]),
                        false,
                    )
                    .clicked()
                    {
                        remove = true;
                    }
                });
            }
        });
        ui.add_space(10.0);
        super::field(
            ui,
            t,
            crate::i18n::t("factoryRecipe", "role.use_when"),
            |ui| {
                text_area(
                    ui,
                    t,
                    &mut role.use_when,
                    "",
                    Id::unique(("role-use", salt)),
                    2,
                    iw,
                );
                super::hint(ui, t, crate::i18n::t("factoryRecipe", "role.use_when_hint"));
            },
        );
        label(
            ui,
            text(
                crate::i18n::t("factory", "dashboard.agents"),
                Type::Micro,
                t.c.text_muted,
            ),
        );
        ui.add_space(4.0);
        let mut drop_agent = None;
        let many = role.kind == RoleKind::Review;
        if !many {
            super::hint(ui, t, crate::i18n::t("factoryRecipe", "role.agents_hint"));
            ui.add_space(4.0);
        }
        for (j, a) in role.agents.iter_mut().enumerate() {
            if agent_row(ui, t, a, Id::unique((salt, j)), many) {
                drop_agent = Some(j);
            }
            if many {
                super::harness::runs_on(ui, t, a);
                prompts::reviewer(ui, t, a, Id::unique(("reviewer", salt, j)), catalog);
            }
            ui.add_space(4.0);
        }
        if let Some(j) = drop_agent {
            role.agents.remove(j);
        }
        if (many || role.agents.is_empty())
            && Button::ghost(crate::i18n::t("factoryRecipe", "role.add_agent"))
                .small()
                .icon("add")
                .show(ui, t)
                .clicked()
        {
            role.agents.push(RecipeAgent::default());
        }
        if many {
            super::harness::panel(ui, t, role);
        }
        prompts::extra_agents(ui, t, role, salt, catalog);
        ui.add_space(10.0);
        ui.with_layout(fields_layout(iw, 424.), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.vertical(|ui| {
                ui.set_width(iw.min(288.));
                super::field(
                    ui,
                    t,
                    crate::i18n::t("factoryRecipe", "role.permission"),
                    |ui| match role.kind {
                        RoleKind::Lead => {
                            label(
                                ui,
                                text(
                                    crate::i18n::t("factoryRecipe", "role.permission_lead"),
                                    Type::Body,
                                    t.c.text_primary,
                                ),
                            );
                            para(
                                ui,
                                crate::i18n::t("factoryRecipe", "role.permission_lead_hint"),
                                Type::Caption,
                                t.c.text_muted,
                            );
                            if !matches!(role.permission.as_str(), "" | "full") {
                                let level = [("level", &role.permission as &dyn std::fmt::Display)];
                                let key = "role.permission_lead_fix";
                                let fix = crate::i18n::tf("factoryRecipe", key, &level);
                                if Button::new(&fix).small().show(ui, t).clicked() {
                                    role.permission = "full".into();
                                }
                            }
                        }
                        RoleKind::Review | RoleKind::MergeReview => {
                            label(
                                ui,
                                text(
                                    crate::i18n::t("factory", "role_kind.review"),
                                    Type::Body,
                                    t.c.text_primary,
                                ),
                            );
                            label(
                                ui,
                                text(
                                    crate::i18n::t("factoryRecipe", "role.permission_review_hint"),
                                    Type::Caption,
                                    t.c.text_muted,
                                ),
                            );
                        }
                        _ => {
                            let current = role.permission.clone();
                            let mut sel: &str = permissions()
                                .iter()
                                .map(|(v, _)| *v)
                                .find(|v| *v == current.as_str())
                                .unwrap_or("");
                            if iw < 288. {
                                egui::ComboBox::from_id_salt(("permission", salt))
                                    .selected_text(
                                        permissions()
                                            .iter()
                                            .find(|x| x.0 == sel)
                                            .map_or(default_permission_label(), |x| x.1),
                                    )
                                    .show_ui(ui, |ui| {
                                        for (v, l) in permissions() {
                                            ui.selectable_value(&mut sel, v, l);
                                        }
                                    });
                            } else {
                                segmented(ui, t, &mut sel, &permissions());
                            }
                            if sel != current {
                                role.permission = sel.to_string();
                            }
                        }
                    },
                );
            });
            ui.vertical(|ui| {
                ui.set_width(120.);
                super::field(
                    ui,
                    t,
                    crate::i18n::t("factoryRecipe", "role.timeout"),
                    |ui| {
                        let mut raw = role
                            .timeout_minutes
                            .map(|m| m.to_string())
                            .unwrap_or_default();
                        text_input(
                            ui,
                            t,
                            &mut raw,
                            crate::i18n::t("factoryRecipe", "role.timeout_placeholder"),
                            Id::unique(("role-timeout", salt)),
                            100.0,
                        );
                        role.timeout_minutes = raw.trim().parse::<u32>().ok();
                        super::hint(ui, t, crate::i18n::t("factoryRecipe", "role.timeout_hint"));
                    },
                );
            });
        });
        para(
            ui,
            crate::i18n::t("factoryRecipe", "role.prompt"),
            Type::BodyStrong,
            t.c.text_primary,
        );
        ui.add_space(8.);
        prompts::editor(
            ui,
            t,
            &mut role.prompt,
            Id::unique(("role-prompt", salt)),
            role.kind,
            false,
            catalog,
        );
        super::live_controls::inline_preview(ui, t, catalog, salt.0, &role.id, false);
        ui.add_space(6.);
        if role.kind == RoleKind::Review
            && let Some(l) = loop_line
        {
            label(
                ui,
                text(
                    crate::i18n::t("factoryLoop", "title"),
                    Type::Micro,
                    t.c.text_muted,
                ),
            );
            ui.add_space(2.0);
            para(ui, l.clone(), Type::Caption, t.c.text_primary);
        }
    });
    remove
}

/// "Default (Full)": only implement and fix roles offer a choice, and both
/// default to full access.
fn default_permission_label() -> &'static str {
    static LABEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LABEL.get_or_init(|| {
        let level = crate::i18n::t("factoryRecipe", "level.full");
        crate::i18n::tf(
            "factoryRecipe",
            "role.permission_default",
            &[("level", &level)],
        )
    })
}

/// Implement / fix role permission levels (`ALLOWED_PERMISSIONS` minus
/// the reviewer-only `review`); empty means the kind's default.
fn permissions() -> [(&'static str, &'static str); 4] {
    [
        ("", default_permission_label()),
        (
            "readonly",
            crate::i18n::t("factoryRecipe", "level.readonly"),
        ),
        (
            "standard",
            crate::i18n::t("factoryRecipe", "level.standard"),
        ),
        ("full", crate::i18n::t("factoryRecipe", "level.full")),
    ]
}

/// One agent row: backend, model, effort. Returns true to remove it.
fn agent_row(ui: &mut Ui, t: &ThemeTokens, a: &mut RecipeAgent, salt: Id, removable: bool) -> bool {
    let mut remove = false;
    let w = ui.available_width();
    ui.with_layout(fields_layout(w, 464.), |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
        let opt = |ui: &mut Ui, v: &mut Option<String>, hint: &str, key: &str, w: f32| {
            let mut raw = v.clone().unwrap_or_default();
            text_input(ui, t, &mut raw, hint, Id::unique(("agent", key, salt)), w);
            *v = Some(raw.trim().to_string()).filter(|x| !x.is_empty());
        };
        let col = if w < 464. { w } else { 150. };
        opt(
            ui,
            &mut a.backend_id,
            crate::i18n::t("factoryRecipe", "agent.app_default"),
            "backend",
            col,
        );
        opt(
            ui,
            &mut a.model,
            crate::i18n::t("factoryRecipe", "agent.default_model"),
            "model",
            col,
        );
        opt(
            ui,
            &mut a.effort,
            crate::i18n::t("factoryRecipe", "agent.effort_default"),
            "effort",
            110.0,
        );
        if removable
            && crate::ui::primitives::icon_button(
                ui,
                t,
                "remove",
                &crate::i18n::tf(
                    "factoryRecipe",
                    "agent.remove",
                    &[("label", &crate::i18n::t("factory", "dashboard.col_agent"))],
                ),
                false,
            )
            .clicked()
        {
            remove = true;
        }
    });
    remove
}

fn add_role(ui: &mut Ui, t: &ThemeTokens, r: &mut Recipe, salt: &str) {
    let id = Id::unique(("recipe-new-role-kind", salt));
    let mut kind: RoleKind = ui.data(|d| d.get_temp(id)).unwrap_or(RoleKind::Implement);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
        label(
            ui,
            text(
                crate::i18n::t("factoryRecipe", "editor.add_role_kind"),
                Type::Caption,
                t.c.text_muted,
            ),
        );
        segmented(
            ui,
            t,
            &mut kind,
            &[
                (
                    RoleKind::Implement,
                    crate::i18n::t("factory", "role_kind.implement"),
                ),
                (
                    RoleKind::Review,
                    crate::i18n::t("factory", "role_kind.review"),
                ),
                (
                    RoleKind::Fix,
                    crate::i18n::t("factory", "tracks.role_short.fix"),
                ),
            ],
        );
        if Button::new(crate::i18n::t("factoryRecipe", "editor.add_role"))
            .small()
            .icon("add")
            .show(ui, t)
            .clicked()
        {
            r.roles.push(new_role(r, kind));
        }
    });
    ui.data_mut(|d| d.insert_temp(id, kind));
}

/// A new role with a unique id (`implement`, `implement-2`, …).
pub fn new_role(r: &Recipe, kind: RoleKind) -> RecipeRole {
    let base = kind.as_str().replace('_', "-");
    let mut id = base.clone();
    let mut n = 2;
    while r.roles.iter().any(|x| x.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    RecipeRole {
        id,
        kind,
        label: match kind {
            RoleKind::Review => crate::i18n::t("factoryRecipe", "editor.new_role_label_review"),
            RoleKind::Fix => crate::i18n::t("factoryRecipe", "editor.new_role_label_fix"),
            _ => crate::i18n::t("factoryRecipe", "editor.new_role_label_implement"),
        }
        .into(),
        agents: vec![RecipeAgent::default()],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::factory::recipe::default_recipe;

    #[test]
    fn recipe_fields_fit_inside_their_pane() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let theme = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut s = AppState::default();
        for width in [242., 300., 362., 420., 487., 580., 720.] {
            let mut draft = RecipeDraft {
                recipe: default_recipe(),
                base: default_recipe(),
                permissions: Default::default(),
                max_workers: "3".into(),
                budget: "20".into(),
                notice: None,
                template_name: "Offline".into(),
            };
            let mut sizes = Vec::new();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut measure = |draw: &mut dyn FnMut(&mut Ui)| {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 4000.)),
                    ));
                    child.set_width(width);
                    child.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    draw(&mut child);
                    sizes.push(child.min_rect().width());
                };
                measure(&mut |ui| {
                    guardrails(
                        ui,
                        &theme,
                        &mut draft,
                        DeliveryMode::IntegrationBranch,
                        false,
                    )
                });
                measure(&mut |ui| {
                    recipe_editor(
                        ui,
                        &theme,
                        &mut draft.recipe,
                        "test",
                        false,
                        &Default::default(),
                        Default::default(),
                    );
                });
                measure(&mut |ui| templates_bar(ui, &mut s, &theme, &mut draft));
            });
            out.textures_delta.clear();
            assert!(
                sizes.iter().all(|w| *w <= width + 1.),
                "pane {width}, guardrails, roles and templates occupied {sizes:?}"
            );
        }
    }
}
