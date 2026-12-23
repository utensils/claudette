//! System › Diagnostics: the file-log level
//! (`diagnostics.log_level`, restart required, locked by `RUST_LOG`), the
//! frontend log verbosity (`diagnostics.frontend_verbosity`, read by the
//! log bridge) and the log directory, plus the CLIs this
//! shell detected.

use egui::{Id, Ui};

use super::kit;
use crate::i18n::t;
use crate::log_filter::LOG_LEVEL_KEY;
use crate::state::{Action, AppState};
use crate::views::Cx;
use crate::views::settings::widgets::{self, Row, row, select_width};

pub use crate::log_filter::VERBOSITY_KEY;

#[derive(Debug, Default)]
pub struct State {
    pub error: Option<String>,
    /// When "Copy path" was clicked (shows "Copied!" for 1.5 s).
    pub copied_at: Option<f64>,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

/// `set_log_level`'s boundary check: empty clears, otherwise it must parse
/// with the same parser as the running logger.
pub fn validate_log_level(level: &str) -> Result<String, String> {
    let trimmed = level.trim();
    if !trimmed.is_empty() {
        crate::log_filter::validate_env_filter(trimmed)
            .map_err(|e| format!("invalid log filter {trimmed:?}: {e}"))?;
    }
    Ok(trimmed.to_string())
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, opened: bool) {
    let t_ = cx.t;
    if opened {
        s.settings_ui.system.diagnostics.error = None;
    }
    widgets::section_title(ui, t_, s_t("diagnostics_title"));
    if let Some(e) = s.settings_ui.system.diagnostics.error.clone() {
        kit::error(ui, t_, &e);
    }

    // Log level.
    let rust_log = std::env::var_os("RUST_LOG").is_some();
    let level = s.settings.get(LOG_LEVEL_KEY).cloned().unwrap_or_default();
    let default_label = s_t("diagnostics_log_level_default");
    let levels = [
        ("", default_label),
        ("warn", "warn"),
        ("info", "info"),
        ("debug", "debug"),
        ("trace", "trace"),
    ];
    let w = select_width(ui, &levels.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    let mut picked = None;
    let desc = if rust_log {
        s_t("diagnostics_log_level_locked_by_rust_log")
    } else {
        s_t("diagnostics_log_level_description")
    };
    row(
        ui,
        t_,
        Row::new("", s_t("diagnostics_log_level_label"))
            .setting_row()
            .desc(desc)
            .control(w, widgets::INPUT_H),
        |ui| {
            picked = kit::select_enabled(
                ui,
                t_,
                Id::unique("diag-log-level"),
                &level,
                &levels,
                w,
                !rust_log,
            )
        },
    );
    if let Some(v) = picked
        && v != level
    {
        match validate_log_level(v) {
            Ok(v) => s.set_setting(LOG_LEVEL_KEY, v),
            Err(e) => s.settings_ui.system.diagnostics.error = Some(e),
        }
    }

    // Frontend verbosity (validated against the known set).
    let stored = s.settings.get(VERBOSITY_KEY).map(String::as_str);
    let current = stored
        .filter(|v| matches!(*v, "errors" | "warnings" | "all"))
        .unwrap_or("errors")
        .to_string();
    let opts = [
        ("errors", s_t("diagnostics_frontend_verbosity_errors")),
        ("warnings", s_t("diagnostics_frontend_verbosity_warnings")),
        ("all", s_t("diagnostics_frontend_verbosity_all")),
    ];
    let w = select_width(ui, &opts.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    let mut picked = None;
    row(
        ui,
        t_,
        Row::new("", s_t("diagnostics_frontend_verbosity_label"))
            .setting_row()
            .desc(s_t("diagnostics_frontend_verbosity_description"))
            .control(w, widgets::INPUT_H),
        |ui| picked = widgets::select(ui, t_, Id::unique("diag-verbosity"), &current, &opts, w),
    );
    if let Some(v) = picked
        && v != current
    {
        crate::log_filter::set_ui_verbosity(Some(v));
        s.set_setting(VERBOSITY_KEY, v);
    }

    // Log directory.
    let dir = claudette::logging::log_dir().map(|path| path.display().to_string());
    let now = ui.input(|i| i.time);
    let copied = s
        .settings_ui
        .system
        .diagnostics
        .copied_at
        .is_some_and(|at| now - at < 1.5);
    if copied {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
    let (open, copy) = log_directory_row(ui, t_, dir.as_deref(), copied);
    if let Some(d) = dir {
        if open {
            s.act(Action::OpenPath(d.clone()));
        }
        if copy {
            ui.ctx().copy_text(d);
            s.settings_ui.system.diagnostics.copied_at = Some(now);
        }
    }

    // Detected CLIs (`Diagnostics`, resolved at hydration). egui-only rows.
    let d = &s.diagnostics;
    let missing = "—".to_string();
    for (label, path) in [
        ("claude", &d.claude_path),
        ("git", &d.git_path),
        ("codex", &d.codex_path),
    ] {
        let desc = path.clone().unwrap_or_else(|| missing.clone());
        row(
            ui,
            t_,
            Row::new("", label)
                .setting_row()
                .desc(&desc)
                .control(0.0, 0.0),
            |_| {},
        );
    }
    // The SQLite database this shell reads (`--data-dir` / CLAUDETTE_DATA_DIR).
    let db = cx.db_path.display().to_string();
    row(
        ui,
        t_,
        Row::new("", "claudette.db")
            .setting_row()
            .desc(&db)
            .control(0.0, 0.0),
        |_| {},
    );
}

fn log_directory_row(
    ui: &mut Ui,
    t: &crate::theme::ThemeTokens,
    dir: Option<&str>,
    copied: bool,
) -> (bool, bool) {
    let reveal = s_t("diagnostics_open_log_dir");
    let copy = s_t("diagnostics_copy_log_path");
    let done = s_t("diagnostics_copy_log_path_copied");
    // Reserve the larger label so the actions don't jump or reflow on click.
    let width = kit::icon_btn_width(ui, Some("folder"), reveal)
        + 8.
        + kit::icon_btn_width(ui, Some("copy"), copy).max(kit::icon_btn_width(
            ui,
            Some("copy"),
            done,
        ));
    let stack = width > ui.available_width();
    let height = if stack {
        2. * kit::ICON_BTN_H + 8.
    } else {
        kit::ICON_BTN_H
    };
    let mut result = (false, false);
    row(
        ui,
        t,
        Row::new("", s_t("diagnostics_log_dir_label"))
            .setting_row()
            .desc(dir.unwrap_or_else(|| s_t("diagnostics_log_dir_unavailable")))
            .control(width, height),
        |ui| {
            let layout = if stack {
                egui::Layout::top_down(egui::Align::Min)
            } else {
                *ui.layout()
            };
            result = ui
                .with_layout(layout, |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::splat(8.);
                    let open = kit::icon_btn(ui, t, Some("folder"), reveal, dir.is_some());
                    let copy = kit::icon_btn(
                        ui,
                        t,
                        Some("copy"),
                        if copied { done } else { copy },
                        dir.is_some(),
                    );
                    (open.clicked(), copy.clicked())
                })
                .inner;
        },
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_actions_fit_and_do_not_jump_during_copy_feedback() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let theme = themes.get(crate::theme::DEFAULT_DARK);
        for width in [760., 287., 210.] {
            let mut sizes = Vec::new();
            for copied in [false, true] {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 500.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                        log_directory_row(ui, &theme, Some("/tmp/logs"), copied);
                        assert!(ui.min_rect().right() <= width + 0.5);
                        sizes.push(ui.min_rect().size());
                    },
                );
                output.textures_delta.clear();
            }
            assert_eq!(sizes[0], sizes[1]);
            if width == 760. {
                assert_eq!(sizes[0].y, 83.);
            } else {
                assert!(sizes[0].y >= 20. + 42. + 12. + 2. * kit::ICON_BTN_H + 8. + 21.);
            }
        }
    }
}
