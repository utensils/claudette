//! System › Help: version and changelog, keyboard
//! shortcuts, docs and the issue tracker.

use egui::Ui;

use super::kit;
use crate::i18n::t;
use crate::state::{Action, AppState};
use crate::views::Cx;

use crate::views::settings::widgets::{self, Row, row};

pub const HELP_DOCS_URL: &str = "https://utensils.io/claudette/getting-started/installation/";
pub const HELP_RELEASE_URL_BASE: &str = "https://github.com/utensils/claudette/releases/tag/";
pub const HELP_ISSUES_URL: &str =
    "https://github.com/utensils/claudette/issues/new?template=bug_report.md";

/// `releaseTagFor`: nightlies share the rolling `nightly` tag.
pub fn release_tag_for(version: &str) -> String {
    if version.contains("-dev.") {
        "nightly".into()
    } else {
        format!("v{version}")
    }
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

fn button_row(
    ui: &mut Ui,
    cx: &Cx,
    label: &str,
    desc: &str,
    icon: &str,
    button: &str,
    enabled: bool,
) -> bool {
    let t_ = cx.t;
    let w = kit::icon_btn_width(ui, Some(icon), button);
    let mut clicked = false;
    row(
        ui,
        t_,
        Row::new("", label)
            .desc(desc)
            .setting_row()
            .control(w, kit::ICON_BTN_H),
        |ui| clicked = kit::icon_btn(ui, t_, Some(icon), button, enabled).clicked(),
    );
    clicked
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    widgets::section_title(ui, cx.t, s_t("help_title"));
    let version = cx.version;
    let desc = if version.is_empty() {
        "—".to_string()
    } else {
        format!("Claudette v{version}")
    };
    if button_row(
        ui,
        cx,
        s_t("help_version_label"),
        &desc,
        "open-external",
        s_t("help_view_changelog"),
        !version.is_empty(),
    ) {
        s.act(Action::OpenUrl(format!(
            "{HELP_RELEASE_URL_BASE}{}",
            release_tag_for(version)
        )));
    }
    if button_row(
        ui,
        cx,
        s_t("help_shortcuts_label"),
        s_t("help_shortcuts_description"),
        "keyboard",
        s_t("help_shortcuts_button"),
        true,
    ) {
        s.act(Action::Os(crate::os::OsAction::ShowShortcuts));
    }
    if button_row(
        ui,
        cx,
        s_t("help_docs_label"),
        s_t("help_docs_description"),
        "file-text",
        s_t("help_docs_button"),
        true,
    ) {
        s.act(Action::OpenUrl(HELP_DOCS_URL.into()));
    }
    if button_row(
        ui,
        cx,
        s_t("help_issues_label"),
        s_t("help_issues_description"),
        "report-bug",
        s_t("help_issues_button"),
        true,
    ) {
        s.act(Action::OpenUrl(HELP_ISSUES_URL.into()));
    }
}
