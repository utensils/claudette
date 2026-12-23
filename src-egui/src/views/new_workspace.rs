//! New Workspace modal: repository picker + optional name, then
//! `ops::workspace::create` (the same core op the GUI, CLI, and server use).

mod inputs;

use egui::{Context, Id, Key, Rect, Sense, Vec2, pos2, vec2};
use std::collections::HashMap;

use crate::state::{Action, AppState, NewWorkspaceState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{
    Button, Level, label, paint_edge_highlight, radius, surface_frame, text, truncated,
};

use super::text_input;

/// A known repository can create directly. Keep the explicit repository
/// and optional name picker for Shift-click on the dashboard.
pub fn begin(s: &mut AppState, repo_id: Option<String>) {
    if let Some(open) = &s.new_workspace
        && open.submitting
        && repo_id.is_some()
        && open.repo_id == repo_id
    {
        let message = crate::i18n::t("modals", "workspace_creation_in_progress");
        s.toasts.push(crate::backend::ToastKind::Info, message);
    }
    if s.new_workspace.is_some() || !s.setup.reviews.is_empty() {
        return;
    }
    let mut st = NewWorkspaceState {
        repo_id: repo_id.clone(),
        just_opened: true,
        ..Default::default()
    };
    if let Some(id) = repo_id
        && let Some(repo) = s.repo(&id)
    {
        let prompt = inputs::prepare(&mut st, repo);
        if s.collapsed_repos.remove(&id) {
            crate::views::sidebar::save(s);
        }
        if !prompt {
            st.quick = true;
            let create = submit(&mut st, id, None);
            s.act(create);
        }
    }
    s.new_workspace = Some(st);
}

fn submit(
    st: &mut NewWorkspaceState,
    repo_id: String,
    input_values: Option<HashMap<String, String>>,
) -> Action {
    if let Some(mut req) = st.scm.take() {
        req.inputs = input_values;
        return Action::Scm(crate::scm_state::ScmAction::StartConfigured(req));
    }
    if let Some(mut request) = st.review.take() {
        request.input_values = input_values;
        return Action::StartReview(request);
    }
    st.submitting = true;
    st.started = Some(std::time::Instant::now());
    Action::CreateWorkspace {
        repo_id,
        name: st.name.trim().to_string(),
        input_values,
    }
}

#[cfg(test)]
mod submit_tests {
    use super::*;

    #[test]
    fn confirming_a_reviews_inputs_closes_the_dialog_with_one_review() {
        let repo: claudette::model::Repository = {
            let mut repo = crate::state::tests_support::repository("r");
            repo.required_inputs = Some(
                serde_json::from_str(
                    r#"[{"type":"string","key":"A","label":"A","required":false}]"#,
                )
                .expect("inputs"),
            );
            repo
        };
        let mut s = AppState::default();
        s.repos.push(repo);
        begin(&mut s, Some("r".into()));
        s.new_workspace.as_mut().expect("open").review = Some(Box::default());
        let tokens = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_LIGHT);
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let draw = |s: &mut AppState, events| {
            let mut out = None;
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| out = Some(show(ui.ctx(), &tokens, s)),
            )
            .textures_delta
            .clear();
            out.expect("drawn")
        };
        draw(&mut s, Vec::new());
        draw(&mut s, Vec::new());
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let (action, close) = draw(
            &mut s,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
                enter,
            ],
        );
        assert!(matches!(action, Some(Action::StartReview(_))), "{action:?}");
        assert!(close);
        assert!(s.new_workspace.is_none());
    }
}

/// Returns the action to run (create) and whether the modal should close.
pub fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) -> (Option<Action>, bool) {
    let Some(mut st) = s.new_workspace.take() else {
        return (None, true);
    };
    if st.quick {
        let Some(repo) = st.repo_id.as_deref().and_then(|id| s.repo(id)) else {
            drop_review(s, &st);
            return (None, true);
        };
        let (action, close) = if repo.required_inputs.as_ref().is_some_and(|v| !v.is_empty()) {
            inputs::show(ctx, t, &mut st, repo)
        } else {
            (None, false)
        };
        if close {
            drop_review(s, &st);
        } else {
            s.new_workspace = Some(st);
        }
        return (action, close);
    }
    if st.repo_id.is_none() {
        st.repo_id = s.repos.first().map(|r| r.id.clone());
    }
    let repos: Vec<(String, String, String)> = s
        .repos
        .iter()
        .map(|r| (r.id.clone(), r.name.clone(), r.path.clone()))
        .collect();
    let mut action = None;
    let mut close = false;
    let name_id = Id::unique("new-ws-name");
    let (width, height) = crate::ui::modal::bounds(ctx, 502.);
    let compact = height < 350.;
    let padding = if compact { 12. } else { 20. };
    let gap = if compact { 8. } else { 16. };
    let modal = crate::ui::modal::new(Id::unique("new-workspace"))
        .backdrop_color(t.c.overlay_bg)
        .frame(
            surface_frame(t, Level::Overlay, padding)
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(ctx, |ui| {
            ui.set_width(width - 2. * (padding + 1.));
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            label(ui, text("New workspace", Type::Title, t.c.text_primary));
            ui.add_space(4.0);
            label(
                ui,
                text(
                    "Creates a git worktree on a new branch and opens a chat.",
                    Type::Caption,
                    t.c.text_muted,
                ),
            );
            ui.add_space(gap);
            label(ui, text("Repository", Type::Caption, t.c.text_muted));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .min_scrolled_height(40.)
                .max_height((height - if compact { 205. } else { 244. }).max(40.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (id, name, path) in &repos {
                        let selected = st.repo_id.as_deref() == Some(id.as_str());
                        let (rect, resp) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                        if selected {
                            ui.painter()
                                .rect_filled(rect, radius(t.radii.md), t.c.selected_bg);
                        } else if resp.hovered() {
                            ui.painter()
                                .rect_filled(rect, radius(t.radii.md), t.c.hover_bg);
                        }
                        icons::paint(
                            ui.painter(),
                            Rect::from_min_size(
                                pos2(rect.left() + 10.0, rect.center().y - 7.0),
                                Vec2::splat(14.0),
                            ),
                            "repository",
                            t.c.text_muted,
                        );
                        let ng = truncated(
                            ui,
                            name,
                            sans(13.0, Weight::Medium),
                            t.c.text_primary,
                            rect.width() - 60.0,
                        );
                        ui.painter().galley(
                            pos2(rect.left() + 32.0, rect.top() + 4.0),
                            ng,
                            t.c.text_primary,
                        );
                        let pg = truncated(
                            ui,
                            path,
                            mono(11.0, Weight::Regular),
                            t.c.text_dim,
                            rect.width() - 60.0,
                        );
                        ui.painter().galley(
                            pos2(rect.left() + 32.0, rect.top() + 22.0),
                            pg,
                            t.c.text_dim,
                        );
                        if selected {
                            icons::paint(
                                ui.painter(),
                                Rect::from_min_size(
                                    pos2(rect.right() - 24.0, rect.center().y - 7.0),
                                    Vec2::splat(14.0),
                                ),
                                "check",
                                t.c.text_primary,
                            );
                        }
                        if resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            if st.repo_id.as_deref() != Some(id) {
                                st.pr_head = None;
                            }
                            st.repo_id = Some(id.clone());
                        }
                    }
                });
            ui.add_space(gap);
            label(ui, text("Name", Type::Caption, t.c.text_muted));
            ui.add_space(6.0);
            let w = ui.available_width();
            let resp = text_input(
                ui,
                t,
                &mut st.name,
                "Leave empty for a generated name",
                name_id,
                w,
            );
            if st.just_opened {
                resp.request_focus();
                st.just_opened = false;
            }
            let submit = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(if compact { 8. } else { 20. });
            ui.horizontal(|ui| {
                crate::ui::modal::actions(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if Button::ghost("Cancel")
                        .enabled(!st.submitting)
                        .show(ui, t)
                        .clicked()
                    {
                        close = true;
                    }
                    let can = st.repo_id.is_some() && !st.submitting;
                    let label = if st.submitting {
                        "Creating…"
                    } else {
                        "Create workspace"
                    };
                    if (Button::primary(label).enabled(can).show(ui, t).clicked() || submit && can)
                        && let Some(repo_id) = st.repo_id.clone()
                    {
                        if let Some(repo) = s.repo(&repo_id)
                            && inputs::prepare(&mut st, repo)
                        {
                            ctx.request_repaint();
                        } else {
                            action = Some(self::submit(&mut st, repo_id, None));
                        }
                    }
                });
            });
        });
    paint_edge_highlight(
        &ctx.layer_painter(modal.response.layer_id),
        modal.response.rect,
        t.radii.xl,
        t.c.edge_highlight,
    );
    if modal.should_close() && !st.submitting {
        close = true;
    }
    if close {
        drop_review(s, &st);
    } else {
        s.new_workspace = Some(st);
    }
    (action, close)
}

/// A dialog closed with its review still in it was cancelled: `submit` takes
/// the review out.
fn drop_review(s: &mut AppState, st: &NewWorkspaceState) {
    if let Some(request) = &st.review {
        crate::views::project::inputs_over(s, request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Event, ToastKind};
    use crate::state::tests_support::repository;

    #[test]
    fn direct_create_is_single_flight_and_waits_for_its_own_result() {
        let mut s = AppState::default();
        s.repos.push(repository("r"));
        begin(&mut s, Some("r".into()));
        s.apply_event(Event::Toast {
            kind: ToastKind::Error,
            message: "unrelated".into(),
        });
        begin(&mut s, Some("r".into()));
        assert!(s.new_workspace.as_ref().unwrap().submitting);
        let mut toasts = Vec::new();
        s.toasts.each_message(|m| toasts.push(m.clone()));
        let busy = crate::i18n::t("modals", "workspace_creation_in_progress");
        assert!(toasts.iter().any(|m| m == busy));
        assert!(
            matches!(&s.actions[..], [Action::CreateWorkspace{repo_id, name,input_values:None}] if repo_id=="r" && name.is_empty())
        );
        s.apply_event(Event::WorkspaceSubmitted(Ok(())));
        assert!(s.new_workspace.is_none());
    }

    #[test]
    fn required_inputs_wait_for_the_user_before_allocating_a_workspace() {
        let mut s = AppState::default();
        let mut r = repository("r");
        r.required_inputs =
            Some(serde_json::from_str(r#"[{"type":"string","key":"LAB","label":"Lab"}]"#).unwrap());
        s.repos.push(r);
        begin(&mut s, Some("r".into()));
        assert!(!s.new_workspace.as_ref().unwrap().submitting);
        assert!(s.actions.is_empty() && s.outbox.is_empty());
    }
}
