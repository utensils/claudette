//! System › General and updates: version and
//! update check, update channel (nightly behind a confirm), worktree base
//! directory, then archive on merge, Claudette Terminal, system tray, tray
//! icon style and the interface language.

use egui::{Id, Ui};

use super::kit;
use super::{Action as SysAction, send};
use crate::backend::settings::system::Cmd;
use crate::i18n::t;
use crate::state::{Action, AppState};
use crate::theme::fonts::{CjkScript, ensure_cjk};
use crate::views::Cx;
use crate::views::settings::SettingsAction;
use crate::views::settings::registry::{default_bool, default_of, is_key_modified};
use crate::views::settings::widgets::{self, Row, row, select_width, switch};

#[derive(Debug, Default)]
pub struct State {
    /// The worktree path field (`useState(worktreeBaseDir)`).
    pub worktree: String,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

fn bool_setting(s: &AppState, key: &str) -> bool {
    match s.settings.get(key) {
        Some(v) => v == "true",
        None => default_bool(key),
    }
}

/// The resolved base dir the desktop shows (`worktreeBaseDir`).
fn worktree_base(s: &AppState) -> String {
    s.settings
        .get("worktree_base_dir")
        .filter(|v| !v.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| {
            claudette::path::claudette_home()
                .join("workspaces")
                .to_string_lossy()
                .into_owned()
        })
}

#[allow(clippy::too_many_arguments)]
fn toggle_row(
    ui: &mut Ui,
    cx: &Cx,
    s: &mut AppState,
    id: &str,
    key: &'static str,
    label: &str,
    desc: &str,
    first: bool,
) {
    let on = bool_setting(s, key);
    let modified = is_key_modified(key, Some(if on { "true" } else { "false" }));
    let mut flip = false;
    let out = row(
        ui,
        cx.t,
        Row::new(id, label)
            .desc(desc)
            .modified(modified)
            .card(first),
        |ui| flip = switch(ui, cx.t, on),
    );
    if out.reset && on != default_bool(key) {
        flip = true;
    }
    if flip {
        s.set_setting(key, (!on).to_string());
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, _opened: bool) {
    let t_ = cx.t;
    widgets::section_title(ui, t_, s_t("nav_general_updates"));
    if let Some(message) = check_failed_message(&s.updater.phase) {
        kit::error(ui, t_, message);
    }

    widgets::group(ui, t_, None, |ui| {
        version_row(ui, s, cx);
        let enabled = !s.updater.phase.locks_channel();
        ui.add_enabled_ui(enabled, |ui| channel_row(ui, s, cx))
            .response
            .on_disabled_hover_text(s_t("general_channel_locked"));
        worktree_row(ui, s, cx);
    });

    widgets::group(ui, t_, None, |ui| {
        toggle_row(
            ui,
            cx,
            s,
            "archive-on-merge",
            "archive_on_merge",
            s_t("general_archive_on_merge"),
            s_t("general_archive_on_merge_desc"),
            true,
        );
        toggle_row(
            ui,
            cx,
            s,
            "claudette-terminal",
            "claudette_terminal_enabled",
            s_t("general_claudette_terminal"),
            s_t("general_claudette_terminal_desc"),
            false,
        );
        toggle_row(
            ui,
            cx,
            s,
            "system-tray",
            "tray_enabled",
            s_t("general_system_tray"),
            s_t("general_system_tray_desc"),
            false,
        );
        tray_style_row(ui, s, cx);
        language_row(ui, s, cx);
    });
}

const UP_TO_DATE_SECS: f64 = 4.;

/// `general_update_check_failed`: a check the user asked for failed. Background
/// failures never reach `Failed`, and download failures are not check failures.
fn check_failed_message(phase: &crate::backend::updater::Phase) -> Option<&'static str> {
    matches!(
        phase,
        crate::backend::updater::Phase::Failed {
            download: false,
            ..
        }
    )
    .then(|| s_t("general_update_check_failed"))
}

fn version_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    use crate::backend::updater::{Phase, UpdaterAction};
    let t_ = cx.t;
    // "Up to date" falls back to the check button after a few seconds.
    let seen_id = Id::unique("settings-up-to-date-since");
    let now = ui.input(|i| i.time);
    let expired = if matches!(s.updater.phase, Phase::UpToDate) {
        let since = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(seen_id, || now));
        let left = UP_TO_DATE_SECS - (now - since);
        if left > 0. {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        left <= 0.
    } else {
        ui.data_mut(|d| d.remove::<f64>(seen_id));
        false
    };
    let phase = if expired {
        &Phase::Idle
    } else {
        &s.updater.phase
    };
    let mut desc = format!("v{}", cx.version);
    if let Some(v) = phase.version() {
        desc.push(' ');
        desc.push_str(&crate::i18n::tf(
            "settings",
            "general_update_available_suffix",
            &[("version", &v)],
        ));
    }
    // (label, enabled, action, hover)
    let (label, enabled, action, hover): (String, bool, _, Option<String>) = match phase {
        Phase::Checking => (s_t("general_checking").into(), false, None, None),
        Phase::UpToDate => (
            s_t("general_up_to_date").into(),
            true,
            Some(UpdaterAction::Check),
            None,
        ),
        // No build of this release for this machine.
        Phase::Available(o) if !o.stageable => (
            crate::i18n::t("common", "update_view_release").into(),
            true,
            Some(UpdaterAction::ViewRelease),
            Some("This release has no compatible native update. Open the releases page.".into()),
        ),
        // One click downloads, verifies and installs, as in the banner.
        Phase::Available(_) if crate::backend::updater::install::supported() => (
            s_t("general_install_now").into(),
            true,
            Some(UpdaterAction::InstallNow { when_idle: false }),
            None,
        ),
        Phase::Available(_) => (
            "Download & verify".into(),
            true,
            Some(UpdaterAction::Download),
            Some("Downloads the signed release into the data folder and verifies it".into()),
        ),
        Phase::Downloading { .. } => (
            crate::i18n::tf(
                "settings",
                "general_downloading",
                &[("progress", &phase.percent().unwrap_or(0))],
            ),
            false,
            None,
            None,
        ),
        Phase::Waiting(_) => {
            desc.push_str(" · ");
            desc.push_str(s_t("general_update_waiting"));
            (
                s_t("general_install_now").into(),
                true,
                Some(UpdaterAction::Install),
                None,
            )
        }
        Phase::Preparing { .. } => ("Preparing update…".into(), false, None, None),
        Phase::Staged(st) if crate::backend::updater::install::eligible(st) => (
            s_t("general_install_now").into(),
            true,
            Some(UpdaterAction::Install),
            Some("Verify the update, back up this app and restart Claudette".into()),
        ),
        Phase::Staged(st) => (
            "Show staged update".into(),
            true,
            Some(UpdaterAction::Reveal),
            Some(format!(
                "Verified; install by replacing Claudette with the copy in {}",
                st.dir.display()
            )),
        ),
        Phase::Failed { error, download } => (
            s_t("general_check_updates").into(),
            true,
            Some(if *download {
                UpdaterAction::Download
            } else {
                UpdaterAction::Check
            }),
            Some(error.clone()),
        ),
        Phase::Idle => (
            s_t("general_check_updates").into(),
            true,
            Some(UpdaterAction::Check),
            None,
        ),
    };
    let secondary = match phase {
        Phase::Staged(st) if crate::backend::updater::install::eligible(st) => {
            Some((s_t("general_when_idle"), UpdaterAction::InstallWhenIdle))
        }
        Phase::Waiting(_) => Some(("Cancel update", UpdaterAction::CancelWaiting)),
        _ => None,
    };
    let first = kit::icon_btn_width(ui, None, &label);
    let second = secondary
        .as_ref()
        .map_or(0., |(label, _)| kit::icon_btn_width(ui, None, label));
    let combined = first + second + if secondary.is_some() { 8. } else { 0. };
    let stacked = secondary.is_some() && combined > ui.available_width() - 32.;
    let (w, h) = if stacked {
        (first.max(second), kit::ICON_BTN_H * 2. + 8.)
    } else {
        (combined, kit::ICON_BTN_H)
    };
    let mut clicked = None;
    row(
        ui,
        t_,
        Row::new("", s_t("general_app_version"))
            .desc(&desc)
            .control(w, h)
            .card(true),
        |ui| {
            let layout = if stacked {
                egui::Layout::top_down(egui::Align::Min)
            } else {
                *ui.layout()
            };
            ui.with_layout(layout, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
                let r = kit::icon_btn(ui, t_, None, &label, enabled);
                if r.clicked() {
                    clicked = action;
                }
                if let Some(h) = &hover {
                    r.on_hover_text(h);
                }
                if let Some((text, other)) = secondary
                    && kit::icon_btn(ui, t_, None, text, true).clicked()
                {
                    clicked = Some(other);
                }
            });
        },
    );
    if let Some(a) = clicked {
        s.act(Action::Updater(a));
    }
}

fn channel_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let current = if s.settings.get("update_channel").map(String::as_str) == Some("nightly") {
        "nightly"
    } else {
        "stable"
    };
    let options = [
        ("stable", s_t("general_channel_stable")),
        ("nightly", s_t("general_channel_nightly")),
    ];
    let width = select_width(ui, &[options[0].1, options[1].1]);
    let mut picked = None;
    let out = row(
        ui,
        t_,
        Row::new("update-channel", s_t("general_update_channel"))
            .desc(s_t("general_channel_nightly_hint"))
            .modified(is_key_modified("update_channel", Some(current)))
            .control(width, widgets::INPUT_H)
            .card(false),
        |ui| {
            picked = widgets::select(
                ui,
                t_,
                Id::unique("settings-update-channel"),
                current,
                &options,
                width,
            )
        },
    );
    let next = if out.reset { Some("stable") } else { picked };
    match next {
        Some(v) if v == current => {}
        Some("nightly") => ask_nightly(s),
        Some(v) => s.act(Action::Settings(SettingsAction::System(
            SysAction::SetUpdateChannel(v.into()),
        ))),
        None => {}
    }
}

fn worktree_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let field_id = Id::unique("settings-worktree-base-dir");
    let stored = worktree_base(s);
    if !ui.memory(|m| m.has_focus(field_id)) && s.settings_ui.system.general.worktree != stored {
        s.settings_ui.system.general.worktree = stored.clone();
    }
    let browse_w = kit::icon_btn_width(ui, Some("folder-open"), "");
    // WebKit's intrinsic `.input` width.
    const INPUT_W: f32 = 216.0;
    let control_w = INPUT_W + 8.0 + browse_w;
    let mut commit = None;
    let mut browse = false;
    let buf = &mut s.settings_ui.system.general.worktree;
    row(
        ui,
        t_,
        Row::new("worktree-base-dir", s_t("general_worktree_dir"))
            .desc(s_t("general_worktree_desc"))
            .control(control_w, kit::ICON_BTN_H)
            .card(false),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let r = widgets::text_field(
                ui,
                t_,
                field_id,
                buf,
                s_t("general_worktree_placeholder"),
                INPUT_W,
            );
            if r.lost_focus() {
                commit = Some(buf.trim().to_string());
            }
            if kit::icon_btn(ui, t_, Some("folder-open"), "", true)
                .on_hover_text(t("common", "browse"))
                .clicked()
            {
                browse = true;
            }
        },
    );
    if let Some(v) = commit
        && !v.is_empty()
        && v != stored
    {
        s.set_setting("worktree_base_dir", v);
    }
    if browse {
        send(s, Cmd::PickWorktreeDir);
    }
}

fn tray_style_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let stored = s.settings.get("tray_icon_style").map(String::as_str);
    let current = match stored {
        Some(v @ ("light" | "dark" | "color")) => v,
        _ => default_of("tray_icon_style"),
    }
    .to_string();
    let options = [
        ("auto", s_t("general_tray_auto")),
        ("light", s_t("general_tray_light")),
        ("dark", s_t("general_tray_dark")),
        ("color", s_t("general_tray_color")),
    ];
    let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
    let width = select_width(ui, &labels);
    let tray_on = bool_setting(s, "tray_enabled");
    let mut picked = None;
    let out = row(
        ui,
        t_,
        Row::new("tray-icon-style", s_t("general_tray_icon_style"))
            .desc(s_t("general_tray_icon_style_desc"))
            .modified(is_key_modified("tray_icon_style", Some(&current)))
            .control(width, widgets::INPUT_H)
            .card(false),
        |ui| {
            picked = kit::select_enabled(
                ui,
                t_,
                Id::unique("settings-tray-icon-style"),
                &current,
                &options,
                width,
                tray_on,
            )
        },
    );
    let next = if out.reset {
        Some(default_of("tray_icon_style"))
    } else {
        picked
    };
    if let Some(v) = next
        && v != current
    {
        s.set_setting("tray_icon_style", v);
    }
}

/// The language select's values, in display order.
pub const LANGUAGE_OPTIONS: [(&str, &str); 7] = [
    ("en", "general_language_en"),
    ("es", "general_language_es"),
    ("pt-BR", "general_language_pt_br"),
    ("ja", "general_language_ja"),
    ("zh-CN", "general_language_zh_cn"),
    ("de", "general_language_de"),
    ("fr", "general_language_fr"),
];

fn language_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    // 日本語 / 简体中文 need CJK glyphs; Hiragino Sans GB / PingFang /
    // Noto CJK SC / Microsoft YaHei cover both labels.
    ensure_cjk(ui.ctx(), CjkScript::SimplifiedChinese);
    let current = crate::i18n::language();
    let options: Vec<(&str, &str)> = LANGUAGE_OPTIONS.iter().map(|(v, k)| (*v, s_t(k))).collect();
    let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
    let width = select_width(ui, &labels);
    let mut picked = None;
    let out = row(
        ui,
        t_,
        Row::new("language", s_t("general_language"))
            .desc(s_t("general_language_desc"))
            .modified(is_key_modified("language", Some(current)))
            .control(width, widgets::INPUT_H)
            .card(false),
        |ui| {
            picked = widgets::select(
                ui,
                t_,
                Id::unique("settings-language"),
                current,
                &options,
                width,
            )
        },
    );
    let next = if out.reset {
        Some(default_of("language"))
    } else {
        picked
    };
    if let Some(v) = next
        && v != current
    {
        s.act(Action::Settings(SettingsAction::System(
            SysAction::SetLanguage(v.to_string()),
        )));
    }
}

/// `ConfirmNightlyChannelModal`.
pub(crate) fn ask_nightly(s: &mut AppState) {
    s.confirm = Some(crate::ui::modal::Confirm {
        title: t("modals", "nightly_title").to_string(),
        body: kit::strip_tags(t("modals", "nightly_warning")),
        confirm: t("modals", "nightly_confirm").to_string(),
        danger: false,
        action: Action::Settings(SettingsAction::System(SysAction::SetUpdateChannel(
            "nightly".into(),
        ))),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::updater::Phase;

    #[test]
    fn only_a_failed_check_shows_the_check_failed_message() {
        let failed = |download| Phase::Failed {
            error: "offline".into(),
            download,
        };
        assert!(check_failed_message(&failed(false)).is_some());
        assert!(check_failed_message(&failed(true)).is_none());
        assert!(check_failed_message(&Phase::UpToDate).is_none());
    }
}
