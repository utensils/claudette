//! System › Command line: install, update or remove
//! the bundled `claudette` CLI on PATH. Status is read when the section
//! opens; install / uninstall only on click.

use egui::Ui;

use super::{kit, send};
use crate::backend::settings::system::Cmd;
use crate::backend::settings::system::cli::{CliStatus, InstallResult};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::widgets::{self, Row, row};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    Install,
    Uninstall,
}

#[derive(Debug, Default)]
pub struct State {
    pub status: Option<CliStatus>,
    pub busy: Option<Busy>,
    pub error: Option<String>,
    pub last: Option<InstallResult>,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, opened: bool) {
    let t_ = cx.t;
    if opened {
        s.settings_ui.system.cli.error = None;
        s.settings_ui.system.cli.last = None;
        send(s, Cmd::CliStatus);
    }
    widgets::section_title(ui, t_, s_t("nav_command_line"));
    let st = &s.settings_ui.system.cli;
    if let Some(e) = &st.error {
        kit::error(ui, t_, e);
    }
    let status = st.status.clone();
    let busy = st.busy;
    let target = status
        .as_ref()
        .map(|s| s.target_path.display().to_string())
        .unwrap_or_else(|| "…".into());
    let no_bundle = status.as_ref().is_some_and(|s| s.bundled_path.is_none());

    // Buttons, per the three states (current / stale / not installed).
    let (primary, primary_busy, primary_on) = match &status {
        Some(st) if st.installed_current => ("cli_reinstall", "cli_reinstalling", true),
        Some(st) if st.installed_stale => ("cli_update", "cli_updating", !no_bundle),
        Some(_) => ("cli_install", "cli_installing", !no_bundle),
        None => ("cli_install", "cli_installing", false),
    };
    let primary_label = if busy == Some(Busy::Install) {
        s_t(primary_busy)
    } else {
        s_t(primary)
    };
    let show_uninstall = status
        .as_ref()
        .is_some_and(|s| s.installed_current || s.installed_stale);
    let uninstall_label = if busy == Some(Busy::Uninstall) {
        s_t("cli_uninstalling")
    } else {
        s_t("cli_uninstall")
    };
    let mut buttons = vec![(None, primary_label)];
    if show_uninstall {
        buttons.push((None, uninstall_label));
    }
    let control_w = kit::buttons_width(ui, &buttons);
    let desc = tf(
        "settings",
        "cli_install_description",
        &[("target", &target)],
    );
    let mut clicked = None;
    row(
        ui,
        t_,
        Row::new("", s_t("cli_install_label"))
            .desc(&desc)
            .setting_row()
            .control(control_w, kit::ICON_BTN_H),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let r = kit::icon_btn(ui, t_, None, primary_label, busy.is_none() && primary_on);
            let r = if no_bundle {
                r.on_hover_text(s_t("cli_dev_build_warning"))
            } else {
                r
            };
            if r.clicked() {
                clicked = Some(Busy::Install);
            }
            if show_uninstall
                && kit::icon_btn(ui, t_, None, uninstall_label, busy.is_none()).clicked()
            {
                clicked = Some(Busy::Uninstall);
            }
        },
    );
    if let Some(b) = clicked {
        let st = &mut s.settings_ui.system.cli;
        st.busy = Some(b);
        st.error = None;
        send(
            s,
            match b {
                Busy::Install => Cmd::InstallCli,
                Busy::Uninstall => Cmd::UninstallCli,
            },
        );
    }

    if let Some(st) = &status {
        let status_key = if st.installed_current {
            Some("cli_status_installed")
        } else if st.installed_stale {
            Some("cli_status_stale")
        } else {
            None
        };
        if let Some(key) = status_key {
            let d = tf("settings", key, &[("target", &target)]);
            row(
                ui,
                t_,
                Row::new("", s_t("cli_status_label"))
                    .desc(&d)
                    .control(0.0, 0.0),
                |_| {},
            );
        }
    }
    if no_bundle {
        ui.add_space(16.0);
        kit::description(ui, t_, s_t("cli_dev_build_warning"));
        ui.add_space(16.0);
    }
    let last = s.settings_ui.system.cli.last.clone();
    if let Some(res) = last
        && !res.target_dir_on_path
        && let Some(hint) = &res.path_hint
    {
        row(
            ui,
            t_,
            Row::new("", s_t("cli_path_hint_label"))
                .desc(hint)
                .control(0.0, 0.0),
            |_| {},
        );
    }
}
