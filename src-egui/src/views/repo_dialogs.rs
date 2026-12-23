//! The Add repository and Import worktrees modals. State and reducers are in `repo_ops`.

pub(crate) mod servers;
mod worktrees;
use crate::ui::mascot::{self, MascotSize, Pose};

use egui::{Align, Align2, Context, Id, Key, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::i18n::{t as tr, tf};
use crate::repo_ops::RepoAction;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::{
    modal::button,
    primitives::{label, paint_focus_ring, radius, text},
};

use super::workspace_dialogs;

fn compact(ctx: &Context) -> bool {
    ctx.content_rect().height() < 360.
}

fn modal(ctx: &Context, t: &ThemeTokens, id: &str, width: f32, body: impl FnOnce(&mut Ui)) -> bool {
    let mut frame = crate::ui::modal::frame(t);
    if compact(ctx) {
        frame.inner_margin.top = 13;
        frame.inner_margin.bottom = 11;
    }
    let m = crate::ui::modal::new(Id::unique(id))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width.min((ctx.content_rect().width() - 64.).max(180.)));
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            body(ui);
        });
    m.should_close()
}

/// The 48px mascot over one centred line, for a modal
/// that is only waiting or came back empty.
fn mascot_state(ui: &mut Ui, t: &ThemeTokens, pose: Pose, message: &str) {
    let width = ui.available_width().min(300.);
    let mut job =
        egui::text::LayoutJob::simple(message.into(), Type::Body.font(), t.c.text_muted, width);
    job.sections[0].format.line_height = Some(Type::Body.line_height());
    job.halign = Align::Center;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.add_space(16.);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 12.;
        mascot::mascot(ui, pose, MascotSize::S48, t);
        let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
        ui.painter()
            .galley(rect.center_top(), galley, t.c.text_muted);
    });
    ui.add_space(12.);
}

fn error_line(ui: &mut Ui, t: &ThemeTokens, error: Option<&str>) {
    if let Some(e) = error {
        ui.add_space(10.0);
        ui.add(egui::Label::new(text(e, Type::Caption, t.c.accent_error)).wrap());
    }
}

pub fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    show_add(ctx, t, s);
    if s.repo_ops.import.is_some() {
        worktrees::show(ctx, t, s);
    } else if s.repo_ops.servers.is_some() {
        servers::show(ctx, t, s);
    } else if s.view == crate::state::View::Settings {
        crate::views::settings::sections::agents::mcp_selection(ctx, t, s);
    }
}

fn tabs(ui: &mut Ui, t: &ThemeTokens, add: &mut crate::repo_ops::AddRepo) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
    ui.painter().rect(
        r,
        radius(6.),
        t.c.chat_input_bg,
        Stroke::new(1., t.c.divider),
        StrokeKind::Inside,
    );
    let half = (r.width() - 10.) / 2.;
    for (create, key) in [(false, "add_repo_tab_open"), (true, "add_repo_tab_create")] {
        let rect = Rect::from_min_size(
            r.min + vec2(if create { half + 6. } else { 4. }, 4.),
            vec2(half, 26.),
        );
        let button = ui.interact(rect, Id::unique(("repository-tab", create)), Sense::click());
        if button.clicked() && !add.submitting && !add.picking && add.create != create {
            add.quick = false;
            add.create = create;
            add.just_opened = true;
            add.error = None;
        }
        let selected = create == add.create;
        if selected || button.hovered() {
            ui.painter().rect_filled(
                rect,
                radius(4.),
                if selected {
                    t.c.selected_bg
                } else {
                    t.c.hover_bg
                },
            );
        }
        if button.has_focus() {
            paint_focus_ring(ui.painter(), rect, 4., t);
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            tr("modals", key),
            sans(13., Weight::Regular),
            if selected {
                t.c.text_primary
            } else {
                t.c.text_muted
            },
        );
        button.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
}

fn submit_response(ui: &Ui, resp: egui::Response, focus: bool, acts: &mut Vec<RepoAction>) {
    if focus {
        resp.request_focus();
    }
    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        acts.push(RepoAction::SubmitAdd);
    }
}

fn show_add(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(add) = s.repo_ops.add.as_mut() else {
        return;
    };
    let mut acts = Vec::new();
    let busy = add.submitting || add.picking;
    let relink = add.relink.is_some();
    let section_gap = if compact(ctx) { 8. } else { 16. };
    let dismissed = modal(ctx, t, "add-repo", 378., |ui| {
        // Inputs are 34px tall, including border and padding.
        ui.spacing_mut().interact_size.y = 20.;
        let title = if relink {
            "relink_title"
        } else {
            "add_repo_title"
        };
        label(
            ui,
            egui::RichText::new(tr("modals", title))
                .font(sans(16., Weight::SemiBold))
                .line_height(Some(22.4))
                .color(t.c.text_primary),
        );
        ui.add_space(section_gap);
        if let Some(id) = &add.relink
            && let Some(repo) = s.repos.iter().find(|r| &r.id == id)
        {
            let warning = tf("modals", "relink_warning", &[("name", &repo.name)]);
            workspace_dialogs::warning(ui, t, &warning);
        } else {
            tabs(ui, t, add);
            ui.add_space(section_gap);
        }
        let (field, placeholder, confirm, saving) = if relink {
            (
                "relink_new_path_label",
                "relink_new_path_placeholder",
                "relink_confirm",
                "relink_relinking",
            )
        } else if add.create {
            (
                "add_repo_create_location_label",
                "add_repo_create_location_placeholder",
                "add_repo_create_confirm",
                "add_repo_creating",
            )
        } else {
            (
                "add_repo_path_label",
                "add_repo_path_placeholder",
                "add_repo_confirm",
                "add_repo_adding",
            )
        };
        ui.add_space(if relink { 2. } else { 1. });
        label(ui, text(tr("modals", field), Type::Caption, t.c.text_muted));
        ui.add_space(if relink { 5. } else { 6. });
        let focus = std::mem::take(&mut add.just_opened);
        let path = if add.create {
            &mut add.parent
        } else {
            &mut add.path
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            // The button is as tall as the field.
            ui.spacing_mut().interact_size.y = 34.;
            let browse = tr("common", "browse");
            let reserve = if relink {
                0.
            } else {
                ui.painter()
                    .layout_no_wrap(browse.into(), sans(13., Weight::Regular), t.c.text_primary)
                    .size()
                    .x
                    + 42.
            };
            let resp = workspace_dialogs::input(
                ui,
                t,
                path,
                tr("modals", placeholder),
                Id::unique(("add-repo-path", add.create, relink)),
                (ui.available_width() - reserve).max(60.),
            );
            submit_response(ui, resp, focus && !add.create, &mut acts);
            if !relink
                && button(ui, t, if add.picking { "…" } else { browse }, false, !busy).clicked()
            {
                acts.push(RepoAction::Browse);
            }
        });
        // Add is not dimmed for an empty form; `SubmitAdd` ignores it.
        if add.create {
            ui.add_space(12.);
            label(
                ui,
                text(
                    tr("modals", "add_repo_create_name_label"),
                    Type::Caption,
                    t.c.text_muted,
                ),
            );
            ui.add_space(6.);
            let resp = workspace_dialogs::input(
                ui,
                t,
                &mut add.name,
                tr("modals", "add_repo_create_name_placeholder"),
                Id::unique("new-project-name"),
                ui.available_width(),
            );
            submit_response(ui, resp, focus, &mut acts);
        }
        if let Some(error) = add.error.as_deref() {
            egui::ScrollArea::vertical()
                .id_salt("repository-error")
                .max_height((ctx.content_rect().height() - 335.).clamp(28., 100.))
                .min_scrolled_height(24.)
                .show(ui, |ui| error_line(ui, t, Some(error)));
        }
        ui.add_space(section_gap);
        crate::ui::modal::actions(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            if button(ui, t, tr("common", "cancel"), false, !add.submitting).clicked() {
                acts.push(RepoAction::CloseAdd);
            }
            let label = tr("modals", if add.submitting { saving } else { confirm });
            if button(ui, t, label, false, !busy).clicked() {
                acts.push(RepoAction::SubmitAdd);
            }
        });
    });
    if dismissed {
        acts.push(RepoAction::CloseAdd);
    }
    for a in acts {
        s.act(Action::Repo(a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo_ops::{AddRepo, ServerSelection};
    use claudette::mcp::{McpServer, McpSource};

    #[test]
    fn project_errors_and_server_choices_fit_at_maximum_font_size() {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_LIGHT);
        ctx.global_style_mut(|style| crate::theme::visuals::apply(style, &t));
        let mut s = AppState::default();
        // 720 x 480pt at UI size 20.
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(468., 312.));
        let error = Some("The folder already exists. ".repeat(20));
        s.repo_ops.add = Some(AddRepo {
            create: true,
            error: error.clone(),
            ..Default::default()
        });
        for id in ["add-repo", "repo-mcp-selection"] {
            if id == "repo-mcp-selection" {
                s.repo_ops.add = None;
                s.repo_ops.servers = Some(ServerSelection {
                    servers: (0..12)
                        .map(|i| McpServer {
                            name: format!("{}-{i}", "Very long name".repeat(8)),
                            config: serde_json::json!({"command":"/bin/false"}),
                            source: McpSource::ProjectMcpJson,
                        })
                        .collect(),
                    error: error.clone(),
                    ..Default::default()
                });
            }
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
            let rect = ctx.memory(|m| m.area_rect(Id::unique(id))).unwrap();
            assert!(
                screen.expand(0.5).contains_rect(rect),
                "{id} overflowed at {rect:?}"
            );
        }
    }
}
