//! Agents › Automation: every scheduled routine
//! with its schedule and status, soonest first. Run now goes through the
//! same scheduler command as the Loops and Schedules page.

use chrono::{DateTime, Local};
use egui::Ui;

use super::kit::{self, s_t, send};
use crate::backend::Command;
use crate::backend::scheduler::SchedCmd;
use crate::backend::settings::agents::ops::TaskRow;
use crate::backend::settings::agents::{Cmd, Update};
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::sections::system::kit as system;
use crate::views::settings::widgets::{self, Row, row};

#[derive(Debug, Default)]
pub struct TasksUi {
    pub requested: bool,
    loading: bool,
    tasks: Vec<TaskRow>,
    error: Option<String>,
    busy: Option<String>,
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let t = &mut s.settings_ui.agents.tasks;
    match u {
        Update::Tasks(Ok(list)) => {
            t.loading = false;
            t.busy = None;
            t.tasks = list;
        }
        Update::Tasks(Err(e)) | Update::TaskError(e) => {
            t.loading = false;
            t.busy = None;
            t.error = Some(e);
        }
        _ => {}
    }
}

/// A Run now answered: release the row, show why it failed, re-read the list.
pub fn ran(s: &mut AppState, id: Option<&str>, error: Option<&str>) {
    let t = &mut s.settings_ui.agents.tasks;
    if id.is_none() || t.busy.as_deref() != id {
        return;
    }
    t.busy = None;
    t.error = error.map(str::to_owned);
    send(s, Cmd::LoadTasks);
}

/// A routine fired: keep an open list current.
pub fn fired(s: &mut AppState) {
    if s.view == crate::state::View::Settings
        && s.settings_ui.section == "automation"
        && s.settings_ui.agents.tasks.requested
    {
        send(s, Cmd::LoadTasks);
    }
}

fn fire_time(v: Option<&str>) -> String {
    match v {
        None => s_t("automation_not_scheduled").to_string(),
        Some(v) => match DateTime::parse_from_rfc3339(v) {
            Ok(d) => d.with_timezone(&Local).format("%x, %X").to_string(),
            Err(_) => v.to_string(),
        },
    }
}

/// `formatDisabledReason`.
fn disabled_reason(r: Option<&str>) -> Option<String> {
    Some(match r? {
        "workspace_archived" => s_t("automation_disabled_reason_workspace_archived").into(),
        "workspace_unavailable" => s_t("automation_disabled_reason_workspace_unavailable").into(),
        "terminal_dispatch_error" => {
            s_t("automation_disabled_reason_terminal_dispatch_error").into()
        }
        other => other.replace('_', " "),
    })
}

/// `routineDescription`.
pub fn description(t: &TaskRow) -> String {
    let status = if t.enabled {
        s_t("automation_status_enabled")
    } else {
        s_t("automation_status_disabled")
    };
    let next = format!(
        "{}: {}",
        s_t("automation_next_fire"),
        fire_time(t.next_fire_at.as_deref())
    );
    let disabled = match disabled_reason(t.disabled_reason.as_deref()) {
        Some(r) if !t.enabled => format!(" {}: {r}.", s_t("automation_disabled_reason")),
        _ => String::new(),
    };
    let last = t
        .last_error
        .as_deref()
        .filter(|e| !e.is_empty())
        .map(|e| format!(" {}: {e}.", s_t("automation_last_error")))
        .unwrap_or_default();
    if t.wakeup {
        return format!(
            "{}, {status}. {next}.{disabled}{last}",
            s_t("automation_kind_wakeup")
        );
    }
    let schedule = t
        .human_schedule
        .clone()
        .or_else(|| t.cron_expr.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| s_t("automation_unknown_schedule").to_string());
    let mode = if t.recurring {
        s_t("automation_mode_recurring")
    } else {
        s_t("automation_mode_one_shot")
    };
    format!("{schedule}, {mode}, {status}. {next}.{disabled}{last}")
}

/// Soonest first; unscheduled last (`next_fire_at || "zzzz"`).
pub fn sorted(tasks: &[TaskRow]) -> Vec<TaskRow> {
    let mut v = tasks.to_vec();
    v.sort_by(|a, b| {
        let k = |t: &TaskRow| t.next_fire_at.clone().unwrap_or_else(|| "zzzz".into());
        k(a).cmp(&k(b))
    });
    v
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let st = &mut s.settings_ui.agents.tasks;
    let mut refresh = !st.requested;
    // `.sectionHeader`: title and button on one centred row, 32px below.
    let top = ui.cursor().min;
    let width = ui.available_width();
    ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::hover());
    let header = egui::Rect::from_min_size(top, egui::vec2(width, 34.0));
    let mut title =
        ui.new_child(egui::UiBuilder::new().max_rect(header.translate(egui::vec2(0.0, 3.0))));
    widgets::section_title(&mut title, t_, s_t("automation_title"));
    let mut side = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(header)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let label = s_t("automation_refresh");
    let w = system::icon_btn_width(&side, Some("refresh"), label);
    side.allocate_ui_with_layout(
        egui::vec2(w, system::ICON_BTN_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            if system::icon_btn(ui, t_, Some("refresh"), label, !st.loading).clicked() {
                refresh = true;
            }
        },
    );
    ui.add_space(32.0);
    kit::section_desc(ui, t_, s_t("automation_description"));
    if refresh {
        st.requested = true;
        st.loading = true;
        st.error = None;
        send(s, Cmd::LoadTasks);
    }
    let st = &mut s.settings_ui.agents.tasks;
    if let Some(e) = &st.error {
        kit::error(ui, t_, e);
    }
    if st.loading {
        kit::hint(ui, t_, s_t("automation_loading"));
        return;
    }
    if st.tasks.is_empty() {
        kit::hint(ui, t_, s_t("automation_empty"));
        return;
    }
    let mut delete = None;
    let mut run = None;
    for task in sorted(&st.tasks) {
        let busy = st.busy.as_deref() == Some(task.id.as_str());
        let label = task
            .name
            .clone()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| task.id.clone());
        let desc = format!("{}\n{}", description(&task), task.prompt);
        row(
            ui,
            t_,
            Row::new("", &label)
                .desc(&desc)
                .resettable(false)
                .control(68.0, 26.0),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        crate::ui::primitives::icon_button(
                            ui,
                            t_,
                            "play",
                            s_t("automation_run"),
                            false,
                        )
                    })
                    .inner
                    .clicked()
                {
                    run = Some(task.id.clone());
                }
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        crate::ui::primitives::icon_button(
                            ui,
                            t_,
                            "delete",
                            s_t("automation_delete"),
                            false,
                        )
                    })
                    .inner
                    .clicked()
                {
                    delete = Some(task.id.clone());
                }
            },
        );
    }
    if let Some(id) = run {
        st.busy = Some(id.clone());
        st.error = None;
        s.send(Command::Scheduler(SchedCmd::RunNow { id }));
    } else if let Some(id) = delete {
        st.busy = Some(id.clone());
        st.error = None;
        send(s, Cmd::DeleteTask(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, next: Option<&str>) -> TaskRow {
        TaskRow {
            id: id.into(),
            name: None,
            prompt: "p".into(),
            wakeup: false,
            human_schedule: Some("Every day at 09:00".into()),
            cron_expr: Some("0 9 * * *".into()),
            recurring: true,
            enabled: false,
            next_fire_at: next.map(str::to_string),
            disabled_reason: Some("workspace_archived".into()),
            last_error: Some("boom".into()),
        }
    }

    #[test]
    fn a_finished_run_releases_its_row_and_reloads() {
        let mut s = AppState::default();
        s.settings_ui.agents.tasks.busy = Some("a".into());
        ran(&mut s, Some("other"), None);
        assert!(s.outbox.is_empty());
        ran(&mut s, Some("a"), Some("nope"));
        assert_eq!(s.settings_ui.agents.tasks.busy, None);
        assert_eq!(s.settings_ui.agents.tasks.error.as_deref(), Some("nope"));
        assert_eq!(s.outbox.len(), 1);
    }

    #[test]
    fn a_fired_routine_reloads_only_an_open_list() {
        let mut s = AppState::default();
        s.settings_ui.agents.tasks.requested = true;
        fired(&mut s);
        assert!(s.outbox.is_empty());
        s.view = crate::state::View::Settings;
        s.settings_ui.section = "automation".into();
        fired(&mut s);
        assert_eq!(s.outbox.len(), 1);
    }

    #[test]
    fn descriptions_and_order() {
        let t = task("a", None);
        let d = description(&t);
        assert!(d.starts_with("Every day at 09:00, "), "{d}");
        assert!(d.contains(s_t("automation_mode_recurring")));
        assert!(d.contains(s_t("automation_disabled_reason_workspace_archived")));
        assert!(d.ends_with("boom."), "{d}");
        assert_eq!(
            disabled_reason(Some("odd_reason")).as_deref(),
            Some("odd reason")
        );
        let order: Vec<String> = sorted(&[
            task("late", None),
            task("b", Some("2026-12-20T10:00:00Z")),
            task("a", Some("2026-12-20T09:00:00Z")),
        ])
        .into_iter()
        .map(|t| t.id)
        .collect();
        assert_eq!(order, ["a", "b", "late"]);
    }
}
