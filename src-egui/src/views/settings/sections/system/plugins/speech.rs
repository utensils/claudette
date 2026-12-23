//! System and offline dictation providers. Never send a previous offline choice
//! through an OS recognizer without an explicit provider change.
use super::{Controls, details_label, kit, mcp_row, s_t, toggle_expanded};
use crate::backend::voice::{
    DISTIL_ENABLED_KEY, DISTIL_ID, PLATFORM_ENABLED_KEY, SELECTED_KEY, SYSTEM_ID, VoiceAction,
    engine::Availability, model::Task,
};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::views::settings::widgets::{galley, galley_wrapped};
use egui::Ui;

const HAS_BRIDGE: bool = cfg!(all(target_os = "macos", claudette_speech_bridge));
/// Apple Speech or Windows SAPI; Linux has no system recognizer.
const HAS_SYSTEM: bool = HAS_BRIDGE || cfg!(windows);

// Per-platform copy from the voice providers' metadata.
const SYSTEM_DESCRIPTION: &str = if cfg!(target_os = "macos") {
    "Uses native Apple Speech recognition through the operating system. Requires Microphone and Speech Recognition permission."
} else if cfg!(windows) {
    "Uses the Windows Speech API (SAPI 5.4). Captured audio is transcribed locally. Install a Speech Recognizer language pack via Settings → Time & language → Speech if transcription returns no text."
} else {
    "Uses the operating system's speech recognition when it has one."
};
const SYSTEM_PRIVACY: &str = if cfg!(target_os = "macos") {
    "Uses Apple Speech services; offline behavior varies by OS language support"
} else if cfg!(windows) {
    "Local Windows SAPI recognition; audio stays on this machine"
} else {
    "Uses platform services; offline behavior varies by OS"
};
const SYSTEM_ENGINE: &str = if cfg!(target_os = "macos") {
    "Apple Speech"
} else if cfg!(windows) {
    "Windows SAPI"
} else {
    "No setup"
};
const SYSTEM_READY: &str = if cfg!(windows) {
    "Ready via Windows Speech API (SAPI 5.4 — no setup required)"
} else {
    "Ready via Apple Speech"
};
const DISTIL_READY: &str = if cfg!(target_os = "macos") {
    "Ready for offline transcription (Metal)"
} else {
    "Ready for offline transcription (CPU)"
};
const DISTIL_ENGINE: &str = if cfg!(target_os = "macos") {
    "Metal via Candle"
} else {
    "CPU via Candle"
};

/// Whether this app may record, and what to do when it may not. Only macOS
/// can be asked without opening the device.
fn permission(status: Option<&Availability>) -> String {
    if cfg!(windows) {
        return "Microphone access is set by Windows: Settings → Privacy & security → Microphone, with desktop apps allowed.".into();
    }
    if !cfg!(target_os = "macos") {
        return "No permission is needed. If recording fails, check the input device in your sound settings.".into();
    }
    match status {
        Some(Availability::Ready) => "Permission: allowed.".into(),
        Some(Availability::NeedsPermission(_)) => {
            "Permission: not requested yet. Click the microphone in chat to be asked.".into()
        }
        // The bridge's reason names the System Settings pane to change.
        Some(Availability::Unavailable(reason)) => format!("Permission: unavailable. {reason}"),
        None => "Permission: checking…".into(),
    }
}

fn check_permissions(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    if HAS_BRIDGE && kit::icon_btn(ui, t, None, "Check permissions", true).clicked() {
        s.send(crate::backend::Command::Voice(
            crate::backend::voice::VoiceCmd::Status,
        ));
    }
}

/// "Set up permissions": the only prompt outside the composer mic, so it is
/// sent from this click and nothing else.
fn set_up_permissions(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    if !matches!(s.voice.availability, Some(Availability::NeedsPermission(_))) {
        return;
    }
    let preparing = s.voice.preparing;
    let label = s_t(if preparing {
        "plugins_voice_preparing"
    } else {
        "plugins_voice_setup_permissions"
    });
    if kit::icon_btn(ui, t, None, label, !preparing).clicked() {
        s.act(Action::Voice(VoiceAction::SetUp));
    }
}

fn selected(s: &AppState, id: &str) -> bool {
    s.settings.get(SELECTED_KEY).is_some_and(|v| v == id)
}

fn badge(s: &AppState, id: &str, status: &str) -> String {
    if selected(s, id) {
        format!("selected - {status}")
    } else {
        status.into()
    }
}

pub(super) fn providers(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    kit::field_group(ui, t, |ui| {
        kit::group_label(ui, t, s_t("plugins_voice_label"));
        let enabled = s
            .settings
            .get(PLATFORM_ENABLED_KEY)
            .is_none_or(|v| v != "false");
        let expanded = s.settings_ui.system.plugins.expanded.contains(SYSTEM_ID);
        let (label, dot) = match &s.voice.availability {
            _ if !enabled => ("Disabled", t.c.text_faint),
            Some(Availability::Ready) => (SYSTEM_READY, t.c.status_running),
            Some(Availability::NeedsPermission(note)) => (note.as_str(), t.c.accent_primary),
            Some(Availability::Unavailable(_)) => ("Unavailable", t.c.status_stopped),
            None => ("Checking…", t.c.text_dim),
        };
        let controls = if !HAS_SYSTEM {
            Controls::Details
        } else if enabled && !selected(s, SYSTEM_ID) {
            Controls::SelectAndSwitch
        } else {
            Controls::Switch
        };
        let r = mcp_row(
            ui,
            t,
            dot,
            "System dictation",
            enabled,
            &badge(s, SYSTEM_ID, label),
            Some("native"),
            Some(details_label(expanded)),
            controls,
        );
        if r.details {
            toggle_expanded(s, SYSTEM_ID.into());
        }
        if r.toggle {
            s.set_setting(PLATFORM_ENABLED_KEY, (!enabled).to_string());
        }
        if r.select {
            s.set_setting(SELECTED_KEY, SYSTEM_ID);
        }
        if expanded {
            kit::detail_card(ui, t, |ui| {
                kit::description(ui, t, SYSTEM_DESCRIPTION);
                hint(ui, t, SYSTEM_PRIVACY);
                hint(
                    ui,
                    t,
                    &s_t("plugins_voice_acceleration").replace("{{label}}", SYSTEM_ENGINE),
                );
                if let Some(
                    Availability::Unavailable(reason) | Availability::NeedsPermission(reason),
                ) = &s.voice.availability
                {
                    kit::error(ui, t, reason);
                }
                if HAS_SYSTEM {
                    hint(ui, t, &permission(s.voice.availability.as_ref()));
                    ui.horizontal_wrapped(|ui| {
                        if enabled {
                            set_up_permissions(ui, s, t);
                        }
                        check_permissions(ui, s, t);
                    });
                }
            });
        }
        offline(ui, s, t);
    });
}

fn offline(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let enabled = s
        .settings
        .get(DISTIL_ENABLED_KEY)
        .is_none_or(|v| v != "false");
    let expanded = s.settings_ui.system.plugins.expanded.contains(DISTIL_ID);
    let model = &s.voice.model;
    let (label, dot) = if !enabled {
        ("Disabled", t.c.text_faint)
    } else if !model.worker {
        ("Unavailable", t.c.text_faint)
    } else if model.progress.is_some() {
        ("Updating model", t.c.accent_primary)
    } else if model.error.is_some() {
        ("Model error", t.c.status_stopped)
    } else if model.installed {
        (DISTIL_READY, t.c.status_running)
    } else {
        ("Download required", t.c.accent_primary)
    };
    let controls = if !model.worker {
        Controls::Details
    } else if enabled && !selected(s, DISTIL_ID) {
        Controls::SelectAndSwitch
    } else {
        Controls::Switch
    };
    let r = mcp_row(
        ui,
        t,
        dot,
        "Distil-Whisper Large v3",
        enabled && model.worker,
        &badge(s, DISTIL_ID, label),
        Some("offline"),
        Some(details_label(expanded)),
        controls,
    );
    if r.details {
        toggle_expanded(s, DISTIL_ID.into());
    }
    if r.toggle {
        s.set_setting(DISTIL_ENABLED_KEY, (!enabled).to_string());
    }
    if r.select {
        s.set_setting(SELECTED_KEY, DISTIL_ID);
    }
    if expanded {
        kit::detail_card(ui, t, |ui| {
            let model = &s.voice.model;
            ui.add_space(2.);
            kit::description(
                ui,
                t,
                "Private offline transcription using distil-whisper/distil-large-v3 through the native provider interface.",
            );
            if !model.worker {
                kit::hint(
                    ui,
                    t,
                    "Offline recording needs the claudette-voice worker next to the app.",
                );
                return;
            }
            hint(ui, t, "Private after download; audio stays local");
            hint(
                ui,
                t,
                &s_t("plugins_voice_model_size")
                    .replace("{{label}}", "About 1.5 GB plus tokenizer/config files"),
            );
            let dir = claudette::path::claudette_home().join(crate::backend::voice::model::CACHE);
            cache_path(ui, t, &dir.to_string_lossy());
            hint(
                ui,
                t,
                &s_t("plugins_voice_acceleration").replace("{{label}}", DISTIL_ENGINE),
            );
            hint(ui, t, &permission(s.voice.microphone.as_ref()));
            let model = &s.voice.model;
            if let Some(error) = &model.error {
                kit::error(ui, t, error);
            }
            if let Some(pct) = model.progress {
                let line = crate::i18n::tf(
                    "settings",
                    "plugins_voice_downloading_progress",
                    &[("filename", &model.file), ("progress", &format!("{pct}%"))],
                );
                kit::hint(ui, t, &line);
                return;
            }
            if enabled || model.has_files {
                ui.add_space(8.);
            }
            let can_change = s.voice.can_manage_model();
            let (installed, has_files) = (model.installed, model.has_files);
            if enabled && !installed {
                let button =
                    kit::icon_btn(ui, t, None, s_t("plugins_voice_download_model"), can_change);
                if std::mem::take(&mut s.settings_ui.system.plugins.focus_download) {
                    button.scroll_to_me(Some(egui::Align::Center));
                }
                if button.clicked() {
                    s.act(Action::Voice(VoiceAction::Model(Task::Download)));
                }
            }
            check_permissions(ui, s, t);
            let remove = s_t("plugins_voice_remove_model");
            if has_files && kit::icon_btn(ui, t, None, remove, can_change).clicked() {
                let body = "Remove the local Distil-Whisper files? Any app using this profile will need to download the model again.";
                s.confirm = Some(crate::ui::modal::Confirm {
                    title: remove.into(),
                    body: body.into(),
                    confirm: remove.into(),
                    danger: true,
                    action: Action::Voice(VoiceAction::Model(Task::Remove)),
                });
            }
        });
    }
}

fn hint(ui: &mut Ui, t: &ThemeTokens, text: &str) {
    kit::text_block(ui, text, 11., Weight::Regular, t.c.text_dim, 17.05);
}

/// Match the inline code style in .envErrorHint. A narrow pane gets
/// a separate wrapped line so paths never push controls off the card.
fn cache_path(ui: &mut Ui, t: &ThemeTokens, path: &str) {
    let label = s_t("plugins_voice_cache_path");
    let label_g = galley(ui, label, sans(11., Weight::Regular), t.c.text_dim);
    let label_w = label_g.size().x + 4.;
    let w = ui.available_width().max(1.);
    let inline = label_w + 144. <= w;
    if !inline {
        hint(ui, t, label);
    }
    let offset = if inline { label_w } else { 0. };
    let code = galley_wrapped(
        ui,
        path,
        mono(12.5, Weight::Regular),
        t.c.text_primary,
        w - offset - 12.,
        18.75,
    );
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, code.size().y), egui::Sense::hover());
    if inline {
        ui.painter()
            .galley(r.min + egui::vec2(0., 2.), label_g, t.c.text_dim);
    }
    let bg = egui::Rect::from_min_size(
        r.min + egui::vec2(offset, 0.),
        egui::vec2((code.size().x + 12.).min(w - offset), code.size().y),
    );
    ui.painter()
        .rect_filled(bg, 3., crate::ui::chrome::text_wash(t, 0.06));
    ui.painter()
        .galley(bg.min + egui::vec2(6., 0.), code, t.c.text_primary);
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn permission_line_states_access_and_the_way_to_fix_it() {
        assert_eq!(
            permission(Some(&Availability::Ready)),
            "Permission: allowed."
        );
        let ask = permission(Some(&Availability::NeedsPermission(
            "Needs Microphone".into(),
        )));
        assert!(ask.contains("Click the microphone in chat"));
        let denied = Availability::Unavailable("Allow it in System Settings.".into());
        assert!(permission(Some(&denied)).ends_with("Allow it in System Settings."));
    }
}
