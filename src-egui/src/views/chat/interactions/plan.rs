//! The plan approval card: the plan link and preview, the permissions it asks
//! for, one Approve button and the revision field.
use super::actions::{self, Decision, Style};
use super::*;
use crate::i18n::t as tr;
use crate::ui::markdown;
use crate::ui::primitives::truncated;

/// The last two parts of a plan path, as the link names it.
fn short_path(path: &str) -> String {
    let mut parts: Vec<&str> = path.rsplit(['/', '\\']).take(2).collect();
    parts.reverse();
    parts.join("/")
}

/// The plan link and copy button.
fn square(ui: &mut Ui, t: &ThemeTokens, rect: Rect, id: Id, label: &str) -> egui::Response {
    let response = ui.interact(rect, id, Sense::click());
    let over = response.hovered();
    ui.painter().rect(
        rect,
        radius(8.),
        if over {
            tint(t, 13)
        } else {
            t.c.hover_bg_subtle
        },
        Stroke::new(1., if over { tint(t, 77) } else { t.c.divider }),
        StrokeKind::Inside,
    );
    if response.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), rect, 8., t);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn preview(ui: &mut Ui, t: &ThemeTokens, id: Id, cs: &str, p: &PromptInfo, form: &mut PromptForm) {
    let direct = crate::chat_state::direct_plan(&p.input);
    if direct.is_none() && form.plan_path.is_none() {
        return;
    }
    let now = ui.input(|i| i.time);
    let copied = form.preview.copied_until.is_some_and(|until| now < until);
    let loading = form.preview.loading();
    let prefix = tr(
        "chat",
        if loading {
            "plan_approval_loading"
        } else if form.show_plan {
            "plan_approval_hide_plan"
        } else {
            "plan_approval_view_plan"
        },
    );
    let title = if let Some(path) = form.plan_path.as_deref() {
        format!("{prefix} — {}", short_path(path))
    } else if p.input.get("codexPlanContent").is_some() {
        format!("{prefix} — {}", tr("chat", "plan_approval_codex_plan"))
    } else {
        prefix.to_string()
    };
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::hover());
    let link = Rect::from_min_size(row.min, vec2((row.width() - 42.).max(1.), 35.));
    let response = square(ui, t, link, id.with("view"), &title);
    let g = truncated(
        ui,
        &title,
        mono(13., Weight::Regular),
        t.c.accent_primary,
        (link.width() - 30.).max(1.),
    );
    ui.painter().galley(
        pos2(link.left() + 15., link.center().y - g.size().y * 0.5),
        g,
        t.c.accent_primary,
    );
    let toggle = response.on_hover_text(title).clicked();
    let copy_label = tr(
        "chat",
        if copied {
            "plan_approval_copied"
        } else {
            "plan_approval_copy"
        },
    );
    let button = Rect::from_min_size(pos2(row.right() - 34., row.top() + 0.5), vec2(34., 34.));
    let response = square(ui, t, button, id.with("copy"), copy_label);
    crate::ui::icons::paint(
        ui.painter(),
        Rect::from_center_size(button.center(), egui::Vec2::splat(16.)),
        if copied { "check" } else { "copy" },
        t.c.accent_primary,
    );
    let copy = response.on_hover_text(copy_label).clicked();
    ui.add_space(14.);
    if toggle {
        form.show_plan = !form.show_plan;
    }
    // Opening the preview keeps the view where it is.
    if toggle || (form.show_plan && form.preview.loading()) {
        crate::views::chat::transcript::hold::hold(ui);
    }
    if copy {
        form.preview.copy_when_ready = true;
    }
    if (toggle || copy)
        && let Some(path) = &form.plan_path
    {
        form.preview.request(ui.ctx(), cs, path);
    }
    let text = direct.or_else(|| form.preview.content()?.as_ref().ok().map(String::as_str));
    if let Some(text) = text {
        if form.show_plan {
            content_box(ui, t, id, |ui| {
                markdown::render(ui, t, text, &markdown::Style::plan(t), (cs, &p.tool_use_id));
            });
        }
        if form.preview.copy_when_ready {
            ui.ctx().copy_text(text.to_owned());
            form.preview.copied_until = Some(now + 1.5);
            form.preview.copy_when_ready = false;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(1500));
        }
    } else if matches!(form.preview.content(), Some(Err(_))) {
        form.preview.copy_when_ready = false;
        if form.show_plan {
            content_box(ui, t, id, |ui| {
                wrapped(
                    ui,
                    tr("chat", "plan_approval_failed_read"),
                    sans(13., Weight::Regular),
                    t.c.text_primary,
                );
            });
        }
    }
}

/// The plan text: at most 400px, scrolling inside.
fn content_box(ui: &mut Ui, t: &ThemeTokens, id: Id, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .stroke(Stroke::new(1., t.c.divider))
        .corner_radius(radius(8.))
        .inner_margin(Margin::symmetric(18, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt(id.with("plan"))
                .max_height(398.)
                .min_scrolled_height(398.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add_space(14.);
                    add(ui);
                    ui.add_space(14.);
                });
        });
    ui.add_space(14.);
}

fn permissions(ui: &mut Ui, t: &ThemeTokens, input: &Value) {
    let items: Vec<(&str, &str)> = input
        .get("allowedPrompts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| Some((item.get("tool")?.as_str()?, item.get("prompt")?.as_str()?)))
        .collect();
    if !items.is_empty() {
        let label = tr("chat", "plan_approval_requested_permissions");
        item_list(ui, t, label, items.into_iter());
    }
}

/// The revision field; Enter or Send asks for changes.
fn feedback(ui: &mut Ui, t: &ThemeTokens, id: Id, form: &mut PromptForm) -> Option<Reply> {
    let editor = id.with("feedback");
    let enter = ui.memory(|m| m.has_focus(editor))
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let ready = !form.feedback.trim().is_empty() && !form.submitted;
    let send = freeform_row(
        ui,
        t,
        editor,
        &mut form.feedback,
        tr("chat", "plan_approval_feedback_placeholder"),
        id.with("revise"),
        tr("chat", "plan_approval_send"),
        ready,
    );
    ((send || enter) && !form.feedback.trim().is_empty() && !form.submitted).then(|| Reply::Plan {
        approved: false,
        accept_edits: false,
        feedback: Some(form.feedback.trim().to_owned()),
    })
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    cs: &str,
    p: &PromptInfo,
    form: &mut PromptForm,
) -> Option<Reply> {
    let review = p.input.get("claudetteReview").is_some();
    card_frame(ui, t, |ui| {
        let (title, description) = if review {
            (
                "Review Requested",
                "The agent is asking you to review this before it continues.",
            )
        } else {
            (
                tr("chat", "plan_approval_label"),
                tr("chat", "plan_approval_description"),
            )
        };
        card_label(ui, t, None, title);
        let font = sans(14., Weight::Regular);
        wrapped_job(ui, job(description, font, t.c.text_primary, 0., 14. * 1.6));
        ui.add_space(14.);
        preview(ui, t, id, cs, p, form);
        permissions(ui, t, &p.input);
        let label = if review {
            "Approve"
        } else {
            tr("chat", "plan_approval_approve")
        };
        let approve = [Decision {
            key: "approve",
            label,
            help: label,
            style: Style::Primary,
        }];
        if actions::row(ui, t, id, &approve, !form.submitted).is_some() {
            return Some(Reply::Plan {
                approved: true,
                accept_edits: false,
                feedback: None,
            });
        }
        actions::divider(ui, t, tr("chat", "plan_approval_or_feedback"));
        feedback(ui, t, id, form)
    })
}
