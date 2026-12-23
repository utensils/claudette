//! Existing worktrees and the inline, path-specific delete confirmation.
use super::{error_line, modal};
use crate::ui::mascot::Pose;
use crate::ui::modal::button;
use crate::{
    i18n::{t as tr, tf},
    repo_ops::{ImportDialog, ImportRow, RepoAction},
    state::{Action, AppState},
    theme::{
        ThemeTokens,
        fonts::{Type, Weight, sans},
    },
    ui::primitives::{icon_button_sized, label, radius, text, truncated},
    views::settings::sections::{agents::kit::checkbox, workspace::storage_model::format_bytes},
};
use egui::{
    Context, Frame, Id, Margin, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui,
    UiBuilder, Vec2, pos2, vec2,
};

enum Hit {
    Toggle,
    Delete,
}

fn row(ui: &mut Ui, t: &ThemeTokens, item: &mut ImportRow, on: bool, enabled: bool) -> Option<Hit> {
    let found = &item.found;
    let width = ui.available_width();
    let stacked = width < 380.;
    let (r, response) =
        ui.allocate_exact_size(vec2(width, if stacked { 81. } else { 57. }), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(r, radius(6.), t.c.hover_bg);
    }
    let inner = r.shrink(8.);
    let mut check = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(
        inner.min + vec2(0., 2.),
        vec2(22., 18.),
    )));
    let toggled = checkbox(&mut check, t, on, "", enabled);
    let left = inner.left() + 22.;
    let right = inner.right() - 30.;
    let field = Rect::from_min_size(
        pos2(left, inner.top()),
        vec2(if stacked { right - left } else { 160. }, 22.),
    );
    let id = Id::unique(("import-name", &found.path));
    let invalid = on && !claudette::workspace_alloc::is_valid_workspace_name(&item.name);
    let border = if invalid {
        t.c.status_stopped
    } else if ui.memory(|m| m.has_focus(id)) {
        t.c.text_dim
    } else {
        t.c.divider
    };
    ui.painter().rect(
        field,
        radius(4.),
        t.c.chat_input_bg,
        Stroke::new(1., border),
        StrokeKind::Inside,
    );
    let mut input = ui.new_child(UiBuilder::new().max_rect(field.shrink2(vec2(7., 2.))));
    let name = input.add_enabled(
        enabled,
        TextEdit::singleline(&mut item.name)
            .id(id)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .desired_width(field.width() - 14.)
            .font(sans(13., Weight::Medium))
            .text_color(t.c.text_primary),
    );
    if invalid {
        name.on_hover_text("Letters, numbers and inner dashes only");
    }
    let by = if stacked {
        inner.top() + 35.
    } else {
        field.center().y
    };
    let mut end = right;
    if let Some(size) = found.size_bytes {
        let g = ui.painter().layout_no_wrap(
            format_bytes(size),
            sans(10., Weight::Regular),
            t.c.text_dim,
        );
        let b = Rect::from_center_size(
            pos2(right - 6. - g.size().x / 2., by),
            vec2(g.size().x + 12., 18.),
        );
        ui.painter().rect_stroke(
            b,
            radius(3.),
            Stroke::new(1., t.c.divider),
            StrokeKind::Inside,
        );
        ui.painter()
            .galley(b.center() - g.size() / 2., g, t.c.text_dim);
        end = b.left() - 6.;
    }
    let start = if stacked { left } else { field.right() + 6. };
    let branch = Rect::from_min_size(pos2(start, by - 8.), vec2((end - start).max(12.), 16.));
    let g = truncated(
        ui,
        &found.branch_name.to_uppercase(),
        sans(10., Weight::Regular),
        t.c.text_dim,
        branch.width() - 10.,
    );
    ui.painter()
        .rect_filled(branch, radius(3.), t.c.selected_bg);
    ui.painter().galley(
        branch.left_center() + vec2(5., -g.size().y / 2.),
        g,
        t.c.text_dim,
    );
    let path = truncated(
        ui,
        &found.path,
        sans(11., Weight::Regular),
        t.c.text_dim,
        right - left,
    );
    ui.painter().galley(
        pos2(left, inner.bottom() - path.size().y),
        path,
        t.c.text_dim,
    );
    response
        .clone()
        .on_hover_text(format!("{}\n{}", found.branch_name, found.path));
    let tools = Rect::from_center_size(inner.right_center() - vec2(11., 0.), Vec2::splat(22.));
    let mut child = ui.new_child(UiBuilder::new().max_rect(tools));
    if !enabled {
        child.disable();
    }
    let delete = icon_button_sized(
        &mut child,
        t,
        "delete",
        tr("modals", "import_worktrees_delete_tooltip"),
        false,
        14.,
        4.,
    );
    if enabled && delete.clicked() {
        Some(Hit::Delete)
    } else if enabled && (toggled || response.clicked()) {
        Some(Hit::Toggle)
    } else {
        None
    }
}

fn confirm(ui: &mut Ui, t: &ThemeTokens, d: &mut ImportDialog, actions: &mut Vec<RepoAction>) {
    let Some(path) = d.confirm_path.as_ref() else {
        return;
    };
    let mut cancel = false;
    ui.add_space(10.);
    Frame::NONE
        .fill(t.c.selected_bg)
        .stroke(Stroke::new(1., t.c.status_stopped))
        .corner_radius(radius(6.))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let prompt = tf(
                "modals",
                "import_worktrees_delete_confirm",
                &[("path", path)],
            );
            let height = (ui.ctx().content_rect().height() - 340.).clamp(40., 100.);
            ScrollArea::vertical()
                .id_salt("worktree-confirm")
                .min_scrolled_height(40.)
                .max_height(height)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(text(prompt, Type::Caption, t.c.text_primary)).wrap());
                    error_line(ui, t, d.error.as_deref());
                });
            ui.add_space(8.);
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                cancel = button(ui, t, tr("common", "cancel"), false, !d.purging).clicked();
                let key = if d.purging {
                    "import_worktrees_deleting"
                } else {
                    "import_worktrees_delete_confirm_button"
                };
                if button(ui, t, tr("modals", key), true, !d.purging).clicked() {
                    actions.push(RepoAction::PurgeWorktree(path.clone()));
                }
            });
        });
    if cancel {
        d.error = None;
        d.confirm_path = None;
    }
}

pub(super) fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(d) = s.repo_ops.import.as_mut() else {
        return;
    };
    let mut acts = Vec::new();
    let busy = d.importing || d.purging;
    let found = d.rows.as_ref().is_some_and(|r| !r.is_empty());
    let dismissed = modal(
        ctx,
        t,
        "import-worktrees",
        if found { 598. } else { 378. },
        |ui| {
            label(
                ui,
                text(
                    tr(
                        "modals",
                        if found {
                            "import_worktrees_found_title"
                        } else {
                            "import_worktrees_title"
                        },
                    ),
                    Type::Title,
                    t.c.text_primary,
                ),
            );
            let compact = super::compact(ctx);
            ui.add_space(if compact { 6. } else { 14. });
            let Some(rows) = d.rows.as_mut() else {
                let message = tr("modals", "import_worktrees_scanning");
                super::mascot_state(ui, t, Pose::Working, message);
                ui.add_space(16.0);
                crate::ui::modal::actions(ui, |ui| {
                    if button(ui, t, tr("common", "cancel"), false, true).clicked() {
                        acts.push(RepoAction::CloseImport);
                    }
                });
                return;
            };
            let empty = rows.is_empty();
            if empty {
                let message = tr("modals", "import_worktrees_none_found");
                super::mascot_state(ui, t, Pose::Idle, message);
            } else {
                ui.add(
                    egui::Label::new(text(
                        tr("modals", "import_worktrees_found_desc"),
                        Type::Caption,
                        t.c.text_muted,
                    ))
                    .wrap(),
                );
                ui.add_space(if compact { 6. } else { 12. });
                let reserve = if d.confirm_path.is_some() {
                    336.
                } else if d.error.is_some() {
                    262.
                } else {
                    192.
                };
                let max_height = (ctx.content_rect().height() - reserve).clamp(44., 340.);
                ScrollArea::vertical()
                    .id_salt("existing-trees")
                    .min_scrolled_height(44.)
                    .max_height(max_height)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.;
                        for item in rows {
                            let path = &item.found.path;
                            let on = d.selected.contains(path);
                            let hit = row(ui, t, item, on, !busy && d.confirm_path.is_none());
                            match hit {
                                Some(Hit::Toggle) => {
                                    acts.push(RepoAction::ToggleImport(item.found.path.clone()))
                                }
                                Some(Hit::Delete) => {
                                    d.confirm_path = Some(item.found.path.clone());
                                    d.error = None;
                                }
                                None => {}
                            }
                        }
                    });
            }
            if d.confirm_path.is_some() {
                confirm(ui, t, d, &mut acts);
            } else if d.error.is_some() {
                ScrollArea::vertical()
                    .id_salt("import-worktrees-error")
                    .min_scrolled_height(32.)
                    .max_height(64.)
                    .show(ui, |ui| error_line(ui, t, d.error.as_deref()));
            }
            ui.add_space(if compact { 8. } else { 18. });
            let n = d.selected_rows().len();
            let can = n > 0 && !busy && d.confirm_path.is_none() && d.names_valid();
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let close = if empty {
                    tr("common", "close")
                } else {
                    tr("common", "skip")
                };
                if button(ui, t, close, false, !busy).clicked() {
                    acts.push(RepoAction::CloseImport);
                }
                if n > 0 || busy {
                    let label = if d.importing {
                        tr("modals", "import_worktrees_importing").to_string()
                    } else if n == 1 {
                        tf(
                            "modals",
                            "import_worktrees_confirm_singular",
                            &[("count", &n)],
                        )
                    } else {
                        tf(
                            "modals",
                            "import_worktrees_confirm_plural",
                            &[("count", &n)],
                        )
                    };
                    if button(ui, t, &label, false, can).clicked() {
                        acts.push(RepoAction::ImportSelected);
                    }
                }
            });
        },
    );
    if dismissed && !busy {
        if d.confirm_path.take().is_some() {
            d.error = None;
        } else {
            acts.push(RepoAction::CloseImport);
        }
    }
    for a in acts {
        s.act(Action::Repo(a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::repo_ops::DiscoveredWorktree;

    #[test]
    fn worktree_confirmation_stays_on_screen_after_resizing() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_LIGHT);
        ctx.global_style_mut(|style| crate::theme::visuals::apply(style, &t));
        let mut s = AppState::default();
        for (w, h, count) in [
            (1480., 858., 1),
            (626., 415., 12),
            (510., 372., 2),
            (468., 312., 8),
            (880., 515., 1),
        ] {
            let items: Vec<_> = (0..count)
                .map(|i| ImportRow {
                    found: DiscoveredWorktree {
                        path: format!("/projects/{}/worktrees/local-{i}", "long-name ".repeat(9)),
                        branch_name: "feature/testing".into(),
                        head_sha: "abc".into(),
                        suggested_name: format!("local-{i}"),
                        name_valid: true,
                        size_bytes: Some(90),
                    },
                    name: format!("local-{i}"),
                })
                .collect();
            s.repo_ops.import = Some(ImportDialog {
                repo_id: "scratch".into(),
                selected: items.iter().map(|r| r.found.path.clone()).collect(),
                confirm_path: Some(items[0].found.path.clone()),
                rows: Some(items),
                ..Default::default()
            });
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h));
            for _ in 0..4 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| show(ui.ctx(), &t, &mut s),
                );
                out.textures_delta.clear();
            }
            let rect = ctx
                .memory(|m| m.area_rect(Id::unique("import-worktrees")))
                .unwrap();
            assert!(
                screen.expand(0.5).contains_rect(rect),
                "dialog {rect:?} overflowed screen {screen:?}"
            );
        }
    }
}
