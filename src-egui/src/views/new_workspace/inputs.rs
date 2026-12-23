//! Repository inputs are validated with the exact core coercer before a
//! branch or worktree is allocated. The backend validates again on create.

use claudette::model::{Repository, RepositoryInputField as Field, coerce_input_value};
use claudette::ops::workspace::validate_repository_inputs;
use std::sync::Arc;

use egui::Galley;
use egui::text::{LayoutJob, TextFormat};
use egui::{Context, Id, Key, Ui, vec2};

use crate::i18n::{t as tr, tf};
use crate::state::{Action, NewWorkspaceState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{radius, switch_with_colors, text_font};
use crate::views::workspace_dialogs;

pub(super) fn prepare(st: &mut NewWorkspaceState, repo: &Repository) -> bool {
    let Some(values) = crate::backend::scheduler::default_repository_inputs(repo) else {
        return false;
    };
    st.inputs = values;
    st.quick = true;
    st.just_opened = true;
    st.attempted = false;
    true
}

/// The label column: name, variable and note, laid out `width` wide.
fn field_label(ui: &Ui, t: &ThemeTokens, field: &Field, width: f32) -> Vec<Arc<Galley>> {
    let (label, description) = match field {
        Field::Boolean {
            label, description, ..
        }
        | Field::Number {
            label, description, ..
        }
        | Field::String {
            label, description, ..
        } => (label, description),
    };
    let mut job = LayoutJob::default();
    let mut add = |s: &str, font_id, color| {
        let format = TextFormat {
            font_id,
            line_height: Some(18.6),
            color,
            ..Default::default()
        };
        job.append(s, 0.0, format);
    };
    let name = if label.is_empty() { field.key() } else { label };
    let medium = || sans(12.0, Weight::Medium);
    add(name, medium(), t.c.text_primary);
    add(" ", medium(), t.c.text_primary);
    let key = format!("({})", field.key());
    add(&key, mono(11.0, Weight::Regular), t.c.text_dim);
    if !field.is_required() {
        let optional = tr("modals", "required_inputs_optional").trim_start();
        add(" ", medium(), t.c.text_primary);
        add(optional, sans(11.0, Weight::Regular), t.c.text_muted);
    }
    job.wrap.max_width = width;
    let mut lines = vec![ui.painter().layout_job(job)];
    if let Some(note) = description.as_ref().filter(|v| !v.is_empty()) {
        let mut job = LayoutJob::default();
        let format = TextFormat {
            font_id: sans(11.0, Weight::Regular),
            line_height: Some(15.4),
            color: t.c.text_muted,
            ..Default::default()
        };
        job.append(note, 0.0, format);
        job.wrap.max_width = width;
        lines.push(ui.painter().layout_job(job));
    }
    lines
}

fn step_number(value: &mut String, field: &Field, delta: f64) {
    let Field::Number { step, min, max, .. } = field else {
        return;
    };
    let step = step.filter(|s| *s > 0.0 && s.is_finite()).unwrap_or(1.0);
    let current = value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .unwrap_or(0.0);
    let mut next = current + step * delta;
    if let Some(lo) = min {
        next = next.max(*lo);
    }
    if let Some(hi) = max {
        next = next.min(*hi);
    }
    if next.is_finite() {
        // Format fractional steps without displaying binary rounding noise.
        *value = format!("{next:.14e}")
            .parse::<f64>()
            .unwrap_or(next)
            .to_string();
    }
}

fn edit(
    ui: &mut Ui,
    t: &ThemeTokens,
    field: &Field,
    id: Id,
    value: &mut String,
    hint: &str,
) -> egui::Response {
    use egui::{Modifiers, Rect, Sense, Stroke, StrokeKind, TextEdit, pos2};
    let numeric = matches!(field, Field::Number { .. });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect(
        rect,
        radius(6.0),
        t.c.chat_input_bg,
        Stroke::new(1.0, if focused { t.c.text_dim } else { t.c.divider }),
        StrokeKind::Inside,
    );
    if focused {
        workspace_dialogs::focus_ring(ui, t, rect);
    }
    let mut inner = rect.shrink2(vec2(11.0, 1.0));
    if numeric {
        inner.max.x -= 16.0;
        let x = rect.right() - 16.0;
        ui.painter().rect_filled(
            Rect::from_center_size(pos2(x, rect.center().y), vec2(12.0, 16.0)),
            radius(4.0),
            t.c.divider,
        );
        for (key, glyph, delta) in [
            (Key::ArrowUp, "chevron-up", 1.0),
            (Key::ArrowDown, "chevron-down", -1.0),
        ] {
            let at = pos2(x, rect.center().y - 4.0 * delta);
            crate::ui::icons::paint(
                ui.painter(),
                Rect::from_center_size(at, egui::Vec2::splat(8.0)),
                glyph,
                t.c.text_muted,
            );
            let hit =
                Rect::from_center_size(pos2(x, rect.center().y - 7.0 * delta), vec2(18.0, 14.0));
            let arrow = ui
                // For the pointer; the field itself takes the arrow keys.
                .interact(hit, id.with(key), Sense::CLICK)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if arrow.clicked() || (focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)))
            {
                step_number(value, field, delta.into());
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
    }
    ui.place(
        inner,
        TextEdit::singleline(value)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .font(sans(12.0, Weight::Regular))
            .text_color(t.c.text_primary)
            .hint_text(text_font(hint, sans(12.0, Weight::Regular), t.c.text_dim)),
    )
}

fn field_row(ui: &mut Ui, t: &ThemeTokens, st: &mut NewWorkspaceState, field: &Field) -> bool {
    let value = st.inputs.entry(field.key().to_owned()).or_default();
    let mut submit = false;
    let left = (ui.available_width() * 0.46).min(220.0);
    let label = field_label(ui, t, field, left);
    let toggle = matches!(field, Field::Boolean { .. });
    let height = label.iter().map(|g| g.size().y).sum::<f32>() + 2.0 * (label.len() - 1) as f32;
    // The switch sits on a text line, 5pt down a 25pt box.
    let control = if toggle { 25.0 } else { 29.0 };
    let size = vec2(ui.available_width(), height.max(control));
    let (row, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    // Both columns are centred on the row.
    let mut y = row.center().y - height / 2.0;
    for line in label {
        let next = y + line.size().y + 2.0;
        let at = egui::pos2(row.left(), y);
        ui.put(
            egui::Rect::from_min_size(at, vec2(left, line.size().y)),
            |ui: &mut Ui| {
                let r = ui.allocate_response(ui.available_size(), egui::Sense::hover());
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, line.text()));
                ui.painter().galley(at, line.clone(), t.c.text_primary);
                r
            },
        );
        y = next;
    }
    let area = egui::Rect::from_min_max(
        egui::pos2(row.left() + left + 16.0, row.center().y - control / 2.0),
        egui::pos2(row.right(), row.center().y + control / 2.0),
    );
    let right = &mut ui.new_child(egui::UiBuilder::new().max_rect(area));
    right.spacing_mut().interact_size.y = 20.0;
    if toggle {
        right.add_space(5.0);
        let mut on = value == "true";
        if switch_with_colors(right, t, &mut on, t.c.accent_primary, t.c.app_bg).changed() {
            *value = on.to_string();
        }
    } else {
        let hint = match field {
            Field::Number { default, .. } => default.map(|n| n.to_string()).unwrap_or_default(),
            Field::String { placeholder, .. } => placeholder.clone().unwrap_or_default(),
            _ => unreachable!(),
        };
        let id = Id::unique(("workspace-input", &st.repo_id, field.key()));
        let resp = edit(right, t, field, id, value, &hint);
        if st.just_opened {
            resp.request_focus();
            st.just_opened = false;
        }
        submit = resp.lost_focus() && right.input(|i| i.key_pressed(Key::Enter));
    }
    if st.attempted
        && let Err(error) = coerce_input_value(field, value)
    {
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(text_font(
                error,
                sans(12.0, Weight::Regular),
                t.c.status_stopped,
            ))
            .wrap(),
        );
    }
    submit
}

pub(super) fn show(
    ctx: &Context,
    t: &ThemeTokens,
    st: &mut NewWorkspaceState,
    repo: &Repository,
) -> (Option<Action>, bool) {
    let mut confirm = false;
    let mut cancel = false;
    let title = tf(
        "modals",
        "required_inputs_title_repo",
        &[("repo", &repo.name)],
    );
    let dismissed = workspace_dialogs::modal(
        ctx,
        t,
        Id::unique(("required-inputs", &repo.id)),
        &title,
        640.0,
        |ui| {
            workspace_dialogs::warning(ui, t, tr("modals", "required_inputs_warning"));
            ui.add_space(8.0);
            ui.add_enabled_ui(!st.submitting, |ui| {
                for field in repo.required_inputs.iter().flatten() {
                    confirm |= field_row(ui, t, st, field);
                    ui.add_space(12.0);
                }
            });
            ui.add_space(16.0);
            let valid = !st.attempted || validate_repository_inputs(repo, Some(&st.inputs)).is_ok();
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                cancel =
                    workspace_dialogs::action(ui, t, tr("common", "cancel"), false, !st.submitting);
                let label = if st.submitting {
                    "required_inputs_creating"
                } else {
                    "required_inputs_confirm"
                };
                confirm |= workspace_dialogs::action(
                    ui,
                    t,
                    tr("modals", label),
                    true,
                    !st.submitting && valid,
                );
            });
        },
    );
    if st.submitting {
        return (None, false);
    }
    if cancel || dismissed {
        return (None, true);
    }
    if confirm {
        st.attempted = true;
        if let Ok(values) = validate_repository_inputs(repo, Some(&st.inputs)) {
            // A project item and a review have their own in-flight guard and
            // error handling.
            let scm = st.scm.is_some() || st.review.is_some();
            return (Some(super::submit(st, repo.id.clone(), values)), scm);
        }
        ctx.request_repaint();
    }
    (None, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::repository;

    #[test]
    fn input_form_grows_with_validation_and_stays_within_the_viewport() {
        let mut repo = repository("r");
        repo.required_inputs = Some(
            serde_json::from_str(
                r#"[
            {"type":"string","key":"NAME","label":"App","description":"The app name"},
            {"type":"number","key":"PORT","label":"Port","default":4173},
            {"type":"boolean","key":"FLAG","label":"Verbose"},
            {"type":"string","key":"EXTRA","label":"Args","required":false}
        ]"#,
            )
            .unwrap(),
        );
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut st = NewWorkspaceState::default();
        assert!(prepare(&mut st, &repo));
        let mut measure = |height: f32, attempted: bool| {
            st.attempted = attempted;
            let mut card = 0.0;
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(1100.0, height),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    show(ui.ctx(), &t, &mut st, &repo);
                });
                out.textures_delta.clear();
                let rect = ctx
                    .memory(|m| m.area_rect(Id::unique(("required-inputs", &repo.id))))
                    .unwrap();
                assert!(
                    (rect.width() - 640.0).abs() < 2.0,
                    "unexpected width {rect:?}"
                );
                card = rect.height();
            }
            card
        };
        let before = measure(700.0, false);
        assert!((320.0..370.0).contains(&before), "form height {before}");
        let after = measure(700.0, true);
        assert!(
            after > before + 10.0,
            "validation clipped at {after} after {before}"
        );
        let small = measure(380.0, true);
        assert!(
            (280.0..=305.0).contains(&small),
            "small viewport height {small}"
        );
    }

    #[test]
    fn numeric_arrow_steps_are_bounded_and_keep_fractional_precision() {
        let field: Field = serde_json::from_str(
            r#"{"type":"number","key":"RATE","label":"Rate","min":0.1,"max":0.4,"step":0.1}"#,
        )
        .unwrap();
        let mut value = String::new();
        for (step, expected) in [
            (-1.0, "0.1"),
            (1.0, "0.2"),
            (1.0, "0.3"),
            (1.0, "0.4"),
            (1.0, "0.4"),
        ] {
            step_number(&mut value, &field, step);
            assert_eq!(value, expected);
        }
    }

    #[test]
    fn changing_repositories_replaces_inputs_and_validation_uses_the_core_schema() {
        let mut repo = repository("a");
        repo.required_inputs = Some(
            serde_json::from_str(
                r#"[
            {"type":"boolean","key":"FLAG","label":"Flag"},
            {"type":"number","key":"PORT","label":"Port","min":1,"max":5000,"default":500},
            {"type":"string","key":"NAME","label":"Name"},
            {"type":"string","key":"OPTION","label":"Option","required":false}
        ]"#,
            )
            .unwrap(),
        );
        let mut st = NewWorkspaceState::default();
        st.inputs.insert("FROM_OTHER_REPO".into(), "other".into());
        assert!(prepare(&mut st, &repo));
        assert!(!st.inputs.contains_key("FROM_OTHER_REPO"));
        assert_eq!(st.inputs["FLAG"], "false");
        assert_eq!(st.inputs["PORT"], "500");
        assert!(validate_repository_inputs(&repo, Some(&st.inputs)).is_err());
        st.inputs.insert("NAME".into(), "QA".into());
        assert_eq!(
            validate_repository_inputs(&repo, Some(&st.inputs))
                .unwrap()
                .unwrap()["OPTION"],
            ""
        );
        st.inputs.insert("PORT".into(), "9001".into());
        assert!(validate_repository_inputs(&repo, Some(&st.inputs)).is_err());
    }
}
