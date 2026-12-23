//! The summary strip and toolbar over the page, the error boxes and the empty state.

use chrono::NaiveDate;
use egui::{Frame, Margin, Response, Sense, Stroke, Ui, vec2};

use crate::scheduler_state::SchedAction;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Button, label, radius, text_font};
use crate::views::dashboard::segmented_sm;
use crate::views::metrics_modal::table::chip;

use super::model::{self, SchedView, StatusFilter, task_title};
use super::{Page, STATUS_FILTERS, fmt, icon, modal, running_glyph, tr, trf};

/// egui's horizontal() starts with the remainder of the current line.
/// Reserve each cluster's measured width first, so the parent can wrap
/// a whole stat or date navigator before laying out its labels.
fn group(ui: &mut Ui, right: bool, wrap: bool, add: impl FnOnce(&mut Ui)) -> Response {
    let id = ui.next_auto_id().with("scheduler-group");
    let available = ui.max_rect().width();
    let width: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(available);
    let width = width.min(available);
    let mut room = ui.available_size_before_wrap().x;
    // `margin-left: auto`: at the right of this row, or of the next one.
    if right && room < width {
        ui.end_row();
        room = available;
    }
    if right && room > width {
        ui.add_space(room - width);
    }
    let response = ui
        .allocate_ui_with_layout(
            vec2(width, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(wrap),
            |ui| {
                ui.set_max_width(available);
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                add(ui);
            },
        )
        .response;
    let used = response.rect.width();
    if (used - width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_discard("scheduler group width");
    }
    response
}

pub(super) fn error_box(ui: &mut Ui, t: &ThemeTokens, msg: &str) {
    ui.add_space(10.0);
    Frame::NONE
        .fill(t.c.error_bg)
        .stroke(Stroke::new(1.0, t.c.error_border))
        .corner_radius(radius(6.0))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(text_font(
                    msg,
                    sans(Type::Caption.size(), Weight::Regular),
                    t.c.status_stopped,
                ))
                .wrap(),
            );
        });
}

fn stat(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: Option<&str>,
    n: usize,
    word: &str,
    warn: bool,
) -> Response {
    let (fg, num) = if warn {
        (t.c.accent_warning, t.c.accent_warning)
    } else {
        (t.c.text_muted, t.c.text_primary)
    };
    group(ui, false, false, |ui| {
        match glyph {
            Some(g) => {
                icon(ui, g, 14.0, if warn { fg } else { t.c.text_dim });
            }
            None => {
                running_glyph(ui, t);
            }
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        label(
            ui,
            text_font(n.to_string(), mono(Type::Body.size(), Weight::Medium), num),
        );
        label(
            ui,
            text_font(word, sans(Type::Body.size(), Weight::Regular), fg),
        );
    })
}

/// Counts, the next fire, refresh and New scheduled task, over a border.
pub(super) fn summary(ui: &mut Ui, page: &Page, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let sm = &page.d.summary;
    // `.summary` rows are as tall as their 20px line.
    let interact_h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 20.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(20.0, 8.0);
        let glyph = (sm.running == 0).then_some("activity");
        stat(ui, t, glyph, sm.running, tr("summary_running"), false);
        stat(
            ui,
            t,
            Some("repeat"),
            sm.looping,
            tr("summary_looping"),
            false,
        );
        stat(
            ui,
            t,
            Some("schedule"),
            sm.scheduled,
            tr("summary_scheduled"),
            false,
        );
        if sm.attention > 0 {
            let r = stat(
                ui,
                t,
                Some("warning"),
                sm.attention,
                tr("summary_attention"),
                true,
            );
            let r = ui
                .interact(r.rect, r.id.with("click"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.hovered() {
                ui.painter().hline(
                    r.rect.x_range(),
                    r.rect.bottom() + 1.0,
                    Stroke::new(1.0, t.c.accent_warning),
                );
            }
            if r.clicked() {
                out.push(SchedAction::SetFilter(StatusFilter::Attention));
            }
        }
        // `.nextUp`: a divider, then "Next: <title> in 3h".
        let page_w = ui.max_rect().width();
        // Sharing a row with the actions, the line is centred on their 26px.
        let width_of = |text: &str| {
            ui.painter()
                .layout_no_wrap(
                    text.to_owned(),
                    sans(Type::Body.size(), Weight::Medium),
                    t.c.text_primary,
                )
                .size()
                .x
        };
        const ACTIONS: f32 = 240.0;
        let title_w = sm
            .next_up
            .map_or(0.0, |i| width_of(task_title(&page.snap.tasks[i].task)));
        if title_w + width_of(tr("summary_next_label")) + 110.0 + ACTIONS <= page_w {
            ui.spacing_mut().interact_size.y = 26.0;
        }
        let next = group(ui, false, false, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(20.0);
            let font = sans(Type::Body.size(), Weight::Regular);
            match sm.next_up.map(|i| &page.snap.tasks[i].task) {
                Some(task) => {
                    label(
                        ui,
                        text_font(tr("summary_next_label"), font.clone(), t.c.text_muted),
                    );
                    let at = task.next_fire_at.as_deref().and_then(model::parse_ms);
                    let when = trf(
                        "in_time",
                        &[("time", &model::format_countdown(at, page.now))],
                    );
                    let clock = mono(Type::Body.size(), Weight::Regular);
                    let clock_w = ui
                        .painter()
                        .layout_no_wrap(when.clone(), clock.clone(), t.c.text_primary)
                        .size()
                        .x;
                    // Never cut while a row of its own can hold it.
                    let lead_w = ui
                        .painter()
                        .layout_no_wrap(
                            tr("summary_next_label").to_string(),
                            font.clone(),
                            t.c.text_muted,
                        )
                        .size()
                        .x;
                    // The 20px inset and the two gaps.
                    let room = (page_w - clock_w - lead_w - 28.).max(1.);
                    let title = task_title(task);
                    let g = crate::ui::primitives::truncated(
                        ui,
                        title,
                        sans(Type::Body.size(), Weight::Medium),
                        t.c.text_primary,
                        room,
                    );
                    let (r, resp) = ui.allocate_exact_size(g.size(), Sense::hover());
                    ui.painter().galley(r.min, g, t.c.text_primary);
                    resp.on_hover_text(title);
                    label(ui, text_font(when, clock, t.c.text_primary));
                }
                None => {
                    label(
                        ui,
                        text_font(tr("summary_nothing_armed"), font, t.c.text_faint),
                    );
                }
            }
        });
        let r = next.rect;
        ui.painter()
            .vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0, t.c.divider));
        group(ui, true, true, |ui| {
            if Button::ghost("")
                .small()
                .icon("refresh")
                .show(ui, t)
                .on_hover_text(tr("refresh"))
                .clicked()
            {
                out.push(SchedAction::Refresh);
            }
            if Button::primary(tr("new_btn"))
                .small()
                .icon("add")
                .show(ui, t)
                .clicked()
            {
                out.push(SchedAction::NewTask);
            }
        });
    });
    ui.spacing_mut().interact_size.y = interact_h;
    ui.add_space(14.0);
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y - 0.5,
        Stroke::new(1.0, t.c.border_subtle),
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn toolbar(
    ui: &mut Ui,
    s: &AppState,
    page: &Page,
    anchor: NaiveDate,
    today: NaiveDate,
    query: &mut String,
    query_changed: &mut bool,
    out: &mut Vec<SchedAction>,
) {
    let t = page.t;
    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
        let mut v = page.view;
        if segmented_sm(
            ui,
            t,
            &mut v,
            &[
                (SchedView::Week, tr("view_week")),
                (SchedView::Day, tr("view_day")),
                (SchedView::List, tr("view_list")),
            ],
        )
        .changed()
        {
            out.push(SchedAction::SetView(v));
        }
        if page.view != SchedView::List {
            group(ui, false, false, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if Button::ghost("")
                    .small()
                    .icon("chevron-left")
                    .show(ui, t)
                    .on_hover_text(tr("nav_prev"))
                    .clicked()
                {
                    out.push(SchedAction::Shift(-1));
                }
                if Button::ghost(tr("nav_today"))
                    .small()
                    .enabled(anchor != today)
                    .show(ui, t)
                    .clicked()
                {
                    out.push(SchedAction::Today);
                }
                if Button::ghost("")
                    .small()
                    .icon("chevron-right")
                    .show(ui, t)
                    .on_hover_text(tr("nav_next"))
                    .clicked()
                {
                    out.push(SchedAction::Shift(1));
                }
                ui.add_space(8.0);
                let days = &page.d.days;
                let range = match (days.first(), days.last()) {
                    (Some(a), _) if days.len() == 1 => fmt::day(*a),
                    (Some(a), Some(b)) => fmt::range(*a, *b),
                    _ => String::new(),
                };
                label(
                    ui,
                    text_font(
                        range,
                        sans(Type::Body.size(), Weight::SemiBold),
                        t.c.text_primary,
                    ),
                );
            });
        }
        group(ui, true, true, |ui| {
            group(ui, false, true, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                crate::views::settings::a11y::group(ui, tr("filter_label"));
                for ((f, key), count) in STATUS_FILTERS.iter().zip(page.d.counts) {
                    let selected = s.scheduler.filter == *f;
                    if chip(ui, t, tr(key), Some(count as u64), selected) && !selected {
                        out.push(SchedAction::SetFilter(*f));
                    }
                }
            });
            workspace_filter(ui, s, page, out);
            group(ui, false, false, |ui| {
                if search_box(ui, t, query).changed() {
                    *query_changed = true;
                }
            });
            if page.d.finished > 0
                && Button::ghost(&trf("clear_finished", &[("n", &page.d.finished)]))
                    .small()
                    .icon("clear")
                    .show(ui, t)
                    .on_hover_text(tr("clear_finished_title"))
                    .clicked()
            {
                out.push(SchedAction::ClearFinished);
            }
        });
    });
}

/// The workspace select, shown when tasks span more than one workspace.
fn workspace_filter(ui: &mut Ui, s: &AppState, page: &Page, out: &mut Vec<SchedAction>) {
    let ws: Vec<&claudette::model::Workspace> = s
        .workspaces
        .iter()
        .filter(|w| {
            page.snap
                .tasks
                .iter()
                .any(|v| v.task.workspace_id.as_deref() == Some(w.id.as_str()))
        })
        .collect();
    if ws.len() < 2 {
        return;
    }
    let current = s
        .scheduler
        .workspace_filter
        .as_deref()
        .and_then(|id| ws.iter().find(|w| w.id == id))
        .map_or(tr("filter_all_workspaces"), |w| w.branch_name.as_str());
    modal::dropdown(ui, page.t, current, None, true, |ui| {
        if modal::menu_row(
            ui,
            page.t,
            tr("filter_all_workspaces"),
            s.scheduler.workspace_filter.is_none(),
        ) {
            out.push(SchedAction::SetWorkspaceFilter(None));
        }
        for w in &ws {
            let on = s.scheduler.workspace_filter.as_deref() == Some(w.id.as_str());
            if modal::menu_row(ui, page.t, &w.branch_name, on) {
                out.push(SchedAction::SetWorkspaceFilter(Some(w.id.clone())));
            }
        }
    })
    .on_hover_text(tr("filter_workspace"));
}

/// `.search`: a hairline box with a search glyph and a 12px input.
fn search_box(ui: &mut Ui, t: &ThemeTokens, query: &mut String) -> Response {
    Frame::NONE
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(6.0))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.spacing_mut().interact_size.y = 16.0;
            ui.horizontal(|ui| {
                icon(ui, "search", 14.0, t.c.text_dim);
                ui.add(
                    egui::TextEdit::singleline(query)
                        .id_salt("scheduler-search")
                        .frame(Frame::NONE)
                        .margin(Margin::ZERO)
                        .desired_width(166.0)
                        .font(sans(Type::Caption.size(), Weight::Regular))
                        .text_color(t.c.text_primary)
                        .hint_text(text_font(
                            tr("search_placeholder"),
                            sans(Type::Caption.size(), Weight::Regular),
                            t.c.text_dim,
                        )),
                )
            })
            .inner
        })
        .inner
}

/// `.emptyState`: the idle mascot and how to schedule something.
pub(super) fn empty_state(ui: &mut Ui, t: &ThemeTokens) {
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.add_space(56.0);
        crate::ui::mascot::mascot(
            ui,
            crate::ui::mascot::Pose::Idle,
            crate::ui::mascot::MascotSize::S64,
            t,
        );
        label(
            ui,
            text_font(
                tr("empty_title"),
                sans(Type::Title.size(), Weight::SemiBold),
                t.c.text_primary,
            ),
        );
        let font = sans(Type::Body.size(), Weight::Regular);
        let mut job = egui::text::LayoutJob::default();
        let fmt = |color| egui::TextFormat {
            font_id: font.clone(),
            color,
            ..Default::default()
        };
        job.append(tr("empty_body_before"), 0.0, fmt(t.c.text_muted));
        job.append(
            tr("empty_example"),
            4.0,
            egui::TextFormat {
                font_id: mono(Type::Caption.size(), Weight::Regular),
                color: t.c.text_primary,
                background: t.c.surface_raised,
                ..Default::default()
            },
        );
        job.append(tr("empty_body_after"), 4.0, fmt(t.c.text_muted));
        job.wrap.max_width = (ui.available_width() - 48.).clamp(1., 440.);
        job.halign = egui::Align::Center;
        let body = ui.fonts_mut(|f| f.layout_job(job));
        ui.add(egui::Label::new(body));
        ui.add_space(64.0);
    });
}
