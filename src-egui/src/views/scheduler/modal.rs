//! The create / edit modal: type, the
//! repository / workspace / session target, the model pin, the wakeup time
//! or the cron expression (with a live human preview and validation), name,
//! recurring, and the prompt. Saving goes through `backend::scheduler`.

use egui::{
    Color32, Context, Frame, Id, Margin, Rect, Response, Sense, Stroke, StrokeKind, TextEdit, Ui,
    pos2, vec2,
};

use claudette::scheduling::ScheduledTaskKind;

use crate::scheduler_state::SchedAction;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{label, paint_focus_ring, radius, text_font, truncated};
use crate::views::chat::model_picker::{self, PickerModel};

use super::form::{CronPreview, Form, SessionChoice, WsChoice};
use super::tr;

const MODAL_W: f32 = 640.0;
const PAD_X: f32 = 20.0;

/// A `<select>`-like box (`shared.input`): the current value and a chevron;
/// clicking opens `items` in a popup. `compact` is the toolbar's 12px size.
pub fn dropdown(
    ui: &mut Ui,
    t: &ThemeTokens,
    current: &str,
    width: Option<f32>,
    compact: bool,
    items: impl FnOnce(&mut Ui),
) -> Response {
    dropdown_enabled(ui, t, current, width, compact, true, items)
}

#[allow(clippy::too_many_arguments)]
pub fn dropdown_enabled(
    ui: &mut Ui,
    t: &ThemeTokens,
    current: &str,
    width: Option<f32>,
    compact: bool,
    enabled: bool,
    items: impl FnOnce(&mut Ui),
) -> Response {
    let (font, pad, h, bg, rr) = if compact {
        (
            sans(Type::Caption.size(), Weight::Regular),
            8.0,
            24.0,
            t.c.hover_bg_subtle,
            6.0,
        )
    } else {
        (
            sans(Type::Body.size(), Weight::Regular),
            12.0,
            34.0,
            t.c.chat_input_bg,
            6.0,
        )
    };
    let natural = ui
        .painter()
        .layout_no_wrap(current.to_string(), font.clone(), Color32::PLACEHOLDER)
        .size()
        .x
        + pad * 2.0
        + 18.0;
    let w = width.unwrap_or(natural.min(240.0));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), sense);
    let resp = resp.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    });
    let alpha = if enabled { 1.0 } else { 0.5 };
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let border = if open || resp.hovered() {
        t.c.text_dim
    } else {
        t.c.divider
    };
    let p = ui.painter();
    p.rect(
        rect,
        radius(rr),
        bg.gamma_multiply(alpha),
        Stroke::new(1.0, border.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    let g = truncated(ui, current, font, t.c.text_primary, w - pad * 2.0 - 18.0);
    ui.painter().galley(
        pos2(rect.left() + pad, rect.center().y - g.size().y / 2.0),
        g,
        t.c.text_primary.gamma_multiply(alpha),
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            pos2(rect.right() - pad - 6.0, rect.center().y),
            vec2(12.0, 12.0),
        ),
        "chevron-down",
        t.c.text_dim.gamma_multiply(alpha),
    );
    if enabled {
        // A menu above the field can cover macOS window controls at
        // large zoom. Size the scroll area for the side we actually use.
        let screen = ui.ctx().content_rect();
        let inset = if cfg!(target_os = "macos") {
            40. / ui.ctx().zoom_factor()
        } else {
            8.
        };
        let above = rect.top() - screen.top() - inset;
        let below = screen.bottom() - rect.bottom() - 8.;
        let up = above > below && below < 340.;
        let cap = ((if up { above } else { below }) - 18.).clamp(36., 320.);
        let align = if up {
            egui::RectAlign::TOP_START
        } else {
            egui::RectAlign::BOTTOM_START
        };
        egui::Popup::menu(&resp)
            .align(align)
            .align_alternatives(&[])
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                ui.set_width(w.max(160.).min(ui.ctx().content_rect().width() - 24.));
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                egui::ScrollArea::vertical()
                    .min_scrolled_height(32.)
                    .max_height(cap)
                    .show(ui, items);
            });
    }
    resp
}

/// One option row in a [`dropdown`]; `true` when picked.
pub fn menu_row(ui: &mut Ui, t: &ThemeTokens, s: &str, selected: bool) -> bool {
    let w = ui.available_width().max(160.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, radius(t.radii.sm), t.c.hover_bg);
    }
    if selected {
        icons::paint(
            p,
            Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - 6.0), vec2(12.0, 12.0)),
            "check",
            t.c.text_primary,
        );
    }
    let g = truncated(
        ui,
        s,
        sans(Type::Body.size(), Weight::Regular),
        t.c.text_primary,
        w - 32.0,
    );
    ui.painter().galley(
        pos2(r.left() + 24.0, r.center().y - g.size().y / 2.0),
        g,
        t.c.text_primary,
    );
    resp.clicked()
}

fn group_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let (r, _) =
        ui.allocate_exact_size(vec2(ui.available_width().max(160.0), 22.0), Sense::hover());
    ui.painter().text(
        pos2(r.left() + 8.0, r.center().y + 2.0),
        egui::Align2::LEFT_CENTER,
        s.to_uppercase(),
        sans(Type::Micro.size(), Weight::SemiBold),
        t.c.text_dim,
    );
}

fn field_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    label(
        ui,
        text_font(
            s,
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_muted,
        )
        .line_height(Some(18.6)),
    );
    ui.add_space(4.0);
}

/// `shared.btn` / `shared.btnPrimary`: a bordered 30px button with a faint
/// accent fill, which the shared solid `Button` does not offer.
fn modal_btn(ui: &mut Ui, t: &ThemeTokens, s: &str, primary: bool, enabled: bool) -> bool {
    let g = ui.painter().layout_no_wrap(
        s.to_string(),
        sans(Type::Body.size(), Weight::Regular),
        t.c.text_primary,
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 34.0, 30.0), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, s));
    let fill = if enabled && resp.hovered() {
        t.c.hover_bg
    } else if primary {
        t.c.accent_bg
    } else {
        t.c.selected_bg
    };
    let alpha = if enabled { 1.0 } else { 0.5 };
    let p = ui.painter();
    p.rect(
        r,
        radius(6.0),
        fill.gamma_multiply(alpha),
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    p.galley_with_override_text_color(
        r.center() - g.size() / 2.0,
        g,
        t.c.text_primary.gamma_multiply(alpha),
    );
    if resp.has_focus() {
        paint_focus_ring(p, r, 6.0, t);
    }
    enabled
        && resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

fn hint(ui: &mut Ui, s: &str, color: Color32) {
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            text_font(s, sans(Type::Caption.size(), Weight::Regular), color)
                .line_height(Some(18.6)),
        )
        .wrap(),
    );
}

/// `shared.input`: chat-input fill, hairline divider, focus darkens it.
#[allow(clippy::too_many_arguments)]
fn input(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut String,
    hint_text: &str,
    id: Id,
    w: f32,
    mono_font: bool,
    rows: usize,
) -> Response {
    let focused = ui.memory(|m| m.has_focus(id));
    let font = if mono_font {
        mono(Type::Body.size(), Weight::Regular)
    } else {
        sans(Type::Body.size(), Weight::Regular)
    };
    Frame::NONE
        .fill(t.c.chat_input_bg)
        .stroke(Stroke::new(
            1.0,
            if focused { t.c.text_dim } else { t.c.divider },
        ))
        .corner_radius(radius(6.0))
        .inner_margin(Margin::symmetric(12, if rows > 1 { 9 } else { 8 }))
        .show(ui, |ui| {
            // A `datetime-local` box is 38px, a text box 34px.
            if rows == 1 {
                ui.spacing_mut().interact_size.y = if id == Id::unique("sched-fire-at") {
                    20.0
                } else {
                    16.0
                };
            }
            let edit = if rows > 1 {
                TextEdit::multiline(value).desired_rows(rows)
            } else {
                TextEdit::singleline(value)
            };
            ui.add(
                edit.id(id)
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .desired_width(w - 26.0)
                    .font(font)
                    .text_color(t.c.text_primary)
                    .hint_text(text_font(
                        hint_text,
                        sans(Type::Body.size(), Weight::Regular),
                        t.c.text_dim,
                    )),
            )
        })
        .inner
}

fn radio(ui: &mut Ui, t: &ThemeTokens, on: bool, s: &str) -> bool {
    let g = ui.painter().layout_no_wrap(
        s.to_string(),
        sans(Type::Body.size(), Weight::Regular),
        t.c.text_primary,
    );
    let (r, resp) = ui.allocate_exact_size(vec2(12.0 + 6.0 + g.size().x, 20.0), Sense::click());
    let c = pos2(r.left() + 6.0, r.center().y);
    let p = ui.painter();
    p.circle_stroke(
        c,
        5.5,
        Stroke::new(1.0, if on { t.c.text_primary } else { t.c.text_dim }),
    );
    if on {
        p.circle_filled(c, 3.0, t.c.text_primary);
    }
    p.galley(
        pos2(r.left() + 18.0, r.center().y - g.size().y / 2.0),
        g,
        t.c.text_primary,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn checkbox(ui: &mut Ui, t: &ThemeTokens, on: &mut bool, s: &str) {
    let g = ui.painter().layout_no_wrap(
        s.to_string(),
        sans(Type::Body.size(), Weight::Regular),
        t.c.text_muted,
    );
    let (r, resp) = ui.allocate_exact_size(vec2(14.0 + 8.0 + g.size().x, 20.0), Sense::click());
    let b = Rect::from_min_size(pos2(r.left(), r.center().y - 7.0), vec2(14.0, 14.0));
    let p = ui.painter();
    if *on {
        p.rect_filled(b, radius(3.0), t.c.text_primary);
        icons::paint(p, b.shrink(1.0), "check", t.c.app_bg);
    } else {
        p.rect_stroke(
            b,
            radius(3.0),
            Stroke::new(1.0, t.c.text_dim),
            StrokeKind::Inside,
        );
    }
    p.galley(
        pos2(r.left() + 22.0, r.center().y - g.size().y / 2.0),
        g,
        t.c.text_muted,
    );
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        *on = !*on;
    }
}

pub fn show(
    ctx: &Context,
    t: &ThemeTokens,
    s: &AppState,
    form: &mut Form,
    out: &mut Vec<SchedAction>,
) {
    let mut close = false;
    let (width, height) = crate::ui::modal::bounds(ctx, MODAL_W);
    let w = width - PAD_X * 2. - 2.;
    let mut models = model_picker::registry(&s.agents.backends, s.agents.gates);
    models.retain(PickerModel::available);
    let modal = crate::ui::modal::new(Id::unique("scheduler-task-modal"))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(
            Frame::NONE
                .fill(t.c.app_bg)
                .stroke(Stroke::new(1.0, t.c.sidebar_border))
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui())
                .inner_margin(Margin {
                    left: PAD_X as i8,
                    right: PAD_X as i8,
                    top: 16,
                    bottom: 20,
                }),
        )
        .show(ctx, |ui| {
            // Reserve the border, padding and footer before measuring the
            // scrolling fields. A right-to-left layout fills its entire slot.
            ui.set_max_height(height - 38.);
            ui.set_width(w);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let title = if form.edit_id.is_some() {
                tr("modal_edit_title")
            } else {
                tr("modal_title")
            };
            let header = label(
                ui,
                text_font(
                    title,
                    sans(Type::Title.size(), Weight::SemiBold),
                    t.c.text_primary,
                )
                .line_height(Some(22.4)),
            );
            ui.add_space(16.0);
            let reserved = 38.
                + header.rect.height()
                + 16.
                + 16.
                + 30.
                + if form.error.is_some() { 22. } else { 0. };
            let mut scroll = egui::ScrollArea::vertical().id_salt("scheduled-task-fields");
            if std::mem::take(&mut form.scroll_to_top) {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll
                .min_scrolled_height(32.)
                .max_height((height - reserved).max(32.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(w);
                    body(ui, t, s, form, &models, w, out);
                });
            if let Some(e) = &form.error {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(text_font(
                        e,
                        sans(Type::Caption.size(), Weight::Regular),
                        t.c.status_stopped,
                    ))
                    .truncate(),
                )
                .on_hover_text(e);
            }
            ui.add_space(16.0);
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let cancel = crate::i18n::t("common", "cancel");
                if modal_btn(ui, t, cancel, false, !form.submitting) {
                    close = true;
                }
                let label = match (form.edit_id.is_some(), form.submitting) {
                    (true, true) => tr("saving"),
                    (true, false) => tr("save_btn"),
                    (false, true) => tr("creating"),
                    (false, false) => tr("create_btn"),
                };
                if modal_btn(ui, t, label, true, form.can_submit()) {
                    out.push(SchedAction::Submit);
                }
            });
        });
    if modal.should_close() && !form.submitting {
        close = true;
    }
    if close {
        out.push(SchedAction::CloseForm);
    }
}

fn body(
    ui: &mut Ui,
    t: &ThemeTokens,
    s: &AppState,
    form: &mut Form,
    models: &[PickerModel],
    w: f32,
    out: &mut Vec<SchedAction>,
) {
    // Type.
    field_label(ui, t, tr("type_label"));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        ui.spacing_mut().interact_size.y = 20.0;
        if radio(
            ui,
            t,
            form.kind == ScheduledTaskKind::Wakeup,
            tr("type_wakeup"),
        ) {
            form.error = None;
            form.kind = ScheduledTaskKind::Wakeup;
        }
        if radio(ui, t, form.kind == ScheduledTaskKind::Cron, tr("type_cron")) {
            form.error = None;
            form.kind = ScheduledTaskKind::Cron;
        }
    });
    ui.add_space(12.0);

    // Repository | Workspace.
    let half = (w - 12.0) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.vertical(|ui| {
            ui.set_width(half);
            field_label(ui, t, tr("target_repo"));
            let current = s
                .repos
                .iter()
                .find(|r| r.id == form.repo_id)
                .map_or(tr("no_repos"), |r| r.name.as_str());
            dropdown_enabled(
                ui,
                t,
                current,
                Some(half),
                false,
                !s.repos.is_empty(),
                |ui| {
                    for r in &s.repos {
                        if menu_row(ui, t, &r.name, r.id == form.repo_id) {
                            out.push(SchedAction::FormRepo(r.id.clone()));
                        }
                    }
                },
            );
        });
        ui.vertical(|ui| {
            ui.set_width(half);
            field_label(ui, t, tr("target_workspace"));
            let mut list: Vec<&claudette::model::Workspace> = s
                .active_workspaces()
                .filter(|w| w.repository_id == form.repo_id)
                .collect();
            list.sort_by_key(|w| w.sort_order);
            let current = match &form.workspace {
                WsChoice::NewEachRun => tr("new_workspace_option").to_string(),
                WsChoice::Existing(id) => s
                    .workspaces
                    .iter()
                    .find(|w| &w.id == id)
                    .map_or_else(|| id.chars().take(8).collect(), |w| w.name.clone()),
            };
            dropdown_enabled(
                ui,
                t,
                &current,
                Some(half),
                false,
                !form.repo_id.is_empty(),
                |ui| {
                    if menu_row(
                        ui,
                        t,
                        tr("new_workspace_option"),
                        form.workspace == WsChoice::NewEachRun,
                    ) {
                        out.push(SchedAction::FormWorkspace(WsChoice::NewEachRun));
                    }
                    for w in &list {
                        let on = form.workspace == WsChoice::Existing(w.id.clone());
                        if menu_row(ui, t, &w.name, on) {
                            out.push(SchedAction::FormWorkspace(WsChoice::Existing(w.id.clone())));
                        }
                    }
                },
            );
        });
    });
    ui.add_space(12.0);

    // Session.
    field_label(ui, t, tr("target_session"));
    let sessions = match &form.workspace {
        WsChoice::Existing(ws) => s.scheduler.form_sessions.get(ws),
        WsChoice::NewEachRun => None,
    };
    let loading = matches!(&form.workspace, WsChoice::Existing(_)) && sessions.is_none();
    let active = match &form.workspace {
        WsChoice::Existing(ws) => s.active_session_id(ws),
        WsChoice::NewEachRun => None,
    };
    let session_name = |id: &str, name: &str| {
        if Some(id) == active {
            format!("{name} ({})", tr("session_current"))
        } else {
            name.to_string()
        }
    };
    let current = match (&form.workspace, &form.session) {
        (WsChoice::NewEachRun, _) | (_, SessionChoice::NewEachRun) => {
            tr("new_session_option").to_string()
        }
        (_, SessionChoice::Existing(id)) => sessions
            .and_then(|l| l.iter().find(|(sid, _)| sid == id))
            .map_or_else(
                || id.chars().take(8).collect(),
                |(sid, n)| session_name(sid, n),
            ),
    };
    let mut pick: Option<SessionChoice> = None;
    dropdown_enabled(
        ui,
        t,
        &current,
        Some(w),
        false,
        !form.uses_new_workspace(),
        |ui| {
            if menu_row(
                ui,
                t,
                tr("new_session_option"),
                form.session == SessionChoice::NewEachRun,
            ) {
                pick = Some(SessionChoice::NewEachRun);
            }
            for (id, name) in sessions.into_iter().flatten() {
                let on = form.session == SessionChoice::Existing(id.clone());
                if menu_row(ui, t, &session_name(id, name), on) {
                    pick = Some(SessionChoice::Existing(id.clone()));
                }
            }
        },
    );
    if let Some(p) = pick {
        form.session = p;
    }
    let h = if form.uses_new_workspace() {
        tr("new_workspace_hint")
    } else if loading {
        tr("loading_sessions")
    } else if form.uses_new_session() {
        tr("new_session_hint")
    } else {
        tr("reuse_session_hint")
    };
    hint(ui, h, t.c.text_muted);
    ui.add_space(12.0);

    // Model pin.
    field_label(ui, t, tr("model_label"));
    let matched = model_picker::find(models, form.model.as_deref(), form.backend_id.as_deref());
    let stale = form.model.is_some() && matched.is_none();
    let current = match (matched, &form.model) {
        (Some(m), _) => m.label.clone(),
        (None, Some(m)) => {
            crate::i18n::tf("scheduler", "model_unavailable_option", &[("model", m)])
        }
        (None, None) => tr("model_default_option").to_string(),
    };
    let mut picked: Option<Option<&PickerModel>> = None;
    dropdown(ui, t, &current, Some(w), false, |ui| {
        if menu_row(ui, t, tr("model_default_option"), form.model.is_none()) {
            picked = Some(None);
        }
        if stale && let Some(m) = &form.model {
            menu_row(
                ui,
                t,
                &crate::i18n::tf("scheduler", "model_unavailable_option", &[("model", m)]),
                true,
            );
        }
        for g in model_picker::groups(models) {
            group_label(ui, t, &g);
            for m in models.iter().filter(|m| m.group == g) {
                let on = matched.is_some_and(|x| x.id == m.id && x.backend_id == m.backend_id);
                if menu_row(ui, t, &m.label, on) {
                    picked = Some(Some(m));
                }
            }
        }
    });
    match picked {
        Some(None) => {
            form.model = None;
            form.backend_id = None;
        }
        Some(Some(m)) => {
            form.model = Some(m.id.clone());
            // Claude Code rows pin the `anthropic` backend, as React does.
            form.backend_id = Some(m.backend_id.clone().unwrap_or_else(|| "anthropic".into()));
        }
        None => {}
    }
    let h = if stale {
        tr("model_unavailable_hint")
    } else if form.model.is_some() {
        tr("model_pinned_hint")
    } else {
        tr("model_default_hint")
    };
    hint(ui, h, t.c.text_muted);
    ui.add_space(12.0);

    // When.
    match form.kind {
        ScheduledTaskKind::Wakeup => {
            field_label(ui, t, tr("fire_at_label"));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mut changed = input(
                    ui,
                    t,
                    &mut form.fire_at,
                    "YYYY-MM-DD HH:MM",
                    Id::unique("sched-fire-at"),
                    w - 32.0,
                    true,
                    1,
                )
                .changed();
                changed |= crate::ui::datetime_picker::button(
                    ui,
                    t,
                    &mut form.fire_at,
                    Id::unique("sched-fire-at-picker"),
                );
                if changed {
                    form.error = None;
                }
            });
            if super::form::parse_local(&form.fire_at).is_none()
                && form.error.as_deref() != Some(tr("error_bad_time"))
            {
                hint(ui, tr("error_bad_time"), t.c.status_stopped);
            }
            ui.add_space(12.0);
        }
        ScheduledTaskKind::Cron => {
            field_label(ui, t, tr("cron_expr_label"));
            if input(
                ui,
                t,
                &mut form.cron,
                "0 9 * * 1-5",
                Id::unique("sched-cron"),
                w,
                true,
                1,
            )
            .changed()
            {
                form.error = None;
            }
            hint(ui, tr("cron_expr_hint"), t.c.text_muted);
            match form.cron_preview() {
                CronPreview::Empty => {}
                CronPreview::Valid(human) => {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        super::icon(ui, "check", 12.0, t.c.accent_success);
                        label(
                            ui,
                            text_font(
                                human,
                                sans(Type::Caption.size(), Weight::Medium),
                                t.c.text_primary,
                            ),
                        );
                    });
                }
                CronPreview::Invalid => {
                    if form.error.as_deref() != Some(tr("error_bad_cron")) {
                        hint(ui, tr("error_bad_cron"), t.c.status_stopped);
                    }
                }
            }
            ui.add_space(12.0);
            field_label(ui, t, tr("name_label"));
            if input(
                ui,
                t,
                &mut form.name,
                "",
                Id::unique("sched-name"),
                w,
                false,
                1,
            )
            .changed()
            {
                form.error = None;
            }
            ui.add_space(12.0);
            checkbox(ui, t, &mut form.recurring, tr("recurring_label"));
        }
    }

    // Prompt.
    field_label(ui, t, tr("prompt_label"));
    if input(
        ui,
        t,
        &mut form.prompt,
        tr("prompt_placeholder"),
        Id::unique("sched-prompt"),
        w,
        false,
        4,
    )
    .changed()
    {
        form.error = None;
    }
    // The space a `<textarea>` leaves under its baseline.
    ui.add_space(6.0);
}
