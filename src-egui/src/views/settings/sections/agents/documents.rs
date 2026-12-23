//! Agents › Documents:
//! the documents switch, the CDN allowlist chips with an add field, and
//! the Claude artifacts mode radios. Reads and writes go through
//! `claudette::documents::settings`, which validates again on save.

use claudette::model::{ClaudeArtifactsMode, DocumentsUnavailableReason};
use egui::{Id, Ui};

use super::kit::{self, s_t, send};
use crate::backend::settings::agents::ops::{DocsWrite, DocumentsSettingsView};
use crate::backend::settings::agents::{Cmd, Update};
use crate::i18n::tf;
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::registry::is_key_modified;
use crate::views::settings::sections::workspace::kit as radios;
use crate::views::settings::widgets::{self, Row, row, switch};

#[derive(Debug, Default)]
pub struct DocsUi {
    pub requested: bool,
    view: Option<DocumentsSettingsView>,
    error: Option<String>,
    draft: String,
    draft_error: Option<String>,
}

impl DocsUi {
    pub fn remount(&mut self) {
        *self = Self {
            view: self.view.take(),
            ..Self::default()
        };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    Empty,
    Invalid,
    Duplicate,
}

impl HostError {
    fn key(self) -> &'static str {
        match self {
            HostError::Empty => "documents_cdn_error_empty",
            HostError::Invalid => "documents_cdn_error_invalid",
            HostError::Duplicate => "documents_cdn_error_duplicate",
        }
    }
}

/// Trimmed, must match the core's host rule exactly (no
/// scheme, port, path or uppercase), and not already listed.
pub fn check_cdn_host(input: &str, existing: &[String]) -> Result<String, HostError> {
    let host = input.trim();
    if host.is_empty() {
        return Err(HostError::Empty);
    }
    if !claudette::documents::settings::is_valid_host(host) {
        return Err(HostError::Invalid);
    }
    if existing.iter().any(|h| h == host) {
        return Err(HostError::Duplicate);
    }
    Ok(host.to_string())
}

/// The message key for why documents are unavailable.
pub fn unavailable_reason_key(r: Option<DocumentsUnavailableReason>) -> &'static str {
    match r {
        Some(DocumentsUnavailableReason::WebviewHardening) => "documents_unavailable_webview",
        _ => "documents_unavailable_platform",
    }
}

const MODES: [(ClaudeArtifactsMode, &str); 3] = [
    (
        ClaudeArtifactsMode::PreferDocuments,
        "documents_mode_prefer",
    ),
    (
        ClaudeArtifactsMode::AgentChooses,
        "documents_mode_agent_chooses",
    ),
    (ClaudeArtifactsMode::ArtifactsOff, "documents_mode_off"),
];

pub fn apply_update(s: &mut AppState, u: Update) {
    let d = &mut s.settings_ui.agents.docs;
    match u {
        Update::Docs(Ok(v)) => {
            // Keep the shell's settings map (nav "Modified" counts) in step.
            let cdn = serde_json::to_string(&v.cdn_allowlist).unwrap_or_default();
            s.settings
                .insert("documents_enabled".into(), v.enabled.to_string());
            s.settings.insert("documents_cdn_allowlist".into(), cdn);
            s.settings.insert(
                "documents_claude_artifacts_mode".into(),
                v.claude_artifacts_mode.as_str().into(),
            );
            s.settings_ui.agents.docs.view = Some(v);
        }
        Update::Docs(Err(e)) | Update::DocsError(e) => d.error = Some(e),
        _ => {}
    }
}

fn write(s: &mut AppState, w: DocsWrite) {
    s.settings_ui.agents.docs.error = None;
    send(s, Cmd::WriteDocs(w));
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    if !s.settings_ui.agents.docs.requested {
        s.settings_ui.agents.docs.requested = true;
        send(s, Cmd::LoadDocs);
    }
    widgets::section_title(ui, t_, s_t("documents_title"));
    if let Some(e) = s.settings_ui.agents.docs.error.clone() {
        kit::error(ui, t_, &e);
    }
    let Some(v) = s.settings_ui.agents.docs.view.clone() else {
        return;
    };
    let unavailable = !v.available;

    // Enabled.
    let desc = if unavailable {
        s_t(unavailable_reason_key(v.unavailable_reason))
    } else {
        s_t("documents_enabled_desc")
    };
    let mut flip = false;
    let out = row(
        ui,
        t_,
        Row::new("documents-enabled", s_t("documents_enabled"))
            .desc(desc)
            .modified(is_key_modified(
                "documents_enabled",
                Some(&v.enabled.to_string()),
            )),
        |ui| {
            ui.add_enabled_ui(!unavailable, |ui| {
                flip = switch(ui, t_, v.enabled && v.available);
            });
        },
    );
    if flip || (out.reset && !v.enabled) {
        write(s, DocsWrite::Enabled(!v.enabled));
    }

    // CDN allowlist (stacked).
    let json = serde_json::to_string(&v.cdn_allowlist).unwrap_or_default();
    let d = &mut s.settings_ui.agents.docs;
    let mut remove: Option<String> = None;
    let mut add = false;
    let w = ui.available_width();
    let lines = 1 + v.cdn_allowlist.len() / 4;
    let h = lines as f32 * 25.0 + widgets::INPUT_H + d.draft_error.as_ref().map_or(0.0, |_| 22.0);
    let out = row(
        ui,
        t_,
        Row::new("documents-cdn-allowlist", s_t("documents_cdn"))
            .desc(s_t("documents_cdn_desc"))
            .modified(is_key_modified("documents_cdn_allowlist", Some(&json)))
            .stacked()
            .control(w, h),
        |ui| {
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    for host in &v.cdn_allowlist {
                        let tip = tf("settings", "documents_cdn_remove", &[("host", host)]);
                        if kit::chip(ui, t_, host, Some(&tip)) {
                            remove = Some(host.clone());
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let before = d.draft.clone();
                    let r = widgets::mono_field(
                        ui,
                        t_,
                        Id::unique("documents-cdn-add"),
                        &mut d.draft,
                        s_t("documents_cdn_placeholder"),
                        217.0,
                    );
                    if d.draft != before {
                        d.draft_error = None;
                    }
                    crate::views::settings::a11y::label(
                        ui.ctx(),
                        r.id,
                        s_t("documents_cdn_add_label"),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    add = kit::button(ui, t_, s_t("documents_cdn_add"), true).clicked() || enter;
                });
                if let Some(e) = &d.draft_error {
                    kit::error(ui, t_, e);
                }
            });
        },
    );
    if let Some(host) = remove {
        let hosts = v
            .cdn_allowlist
            .iter()
            .filter(|h| **h != host)
            .cloned()
            .collect();
        write(s, DocsWrite::Cdn(hosts));
    }
    if add {
        let d = &mut s.settings_ui.agents.docs;
        match check_cdn_host(&d.draft, &v.cdn_allowlist) {
            Ok(host) => {
                d.draft.clear();
                d.draft_error = None;
                let mut hosts = v.cdn_allowlist.clone();
                hosts.push(host);
                write(s, DocsWrite::Cdn(hosts));
            }
            Err(e) => d.draft_error = Some(s_t(e.key()).to_string()),
        }
    }
    if out.reset {
        let d = &mut s.settings_ui.agents.docs;
        d.draft.clear();
        d.draft_error = None;
        write(s, DocsWrite::Cdn(v.default_cdn_allowlist.clone()));
    }

    // Claude artifacts mode (radios).
    let disabled = !v.enabled || !v.available;
    let desc = if disabled {
        s_t("documents_mode_disabled_hint")
    } else {
        s_t("documents_mode_desc")
    };
    let mut pick = None;
    let out = row(
        ui,
        t_,
        Row::new("documents-claude-artifacts", s_t("documents_mode"))
            .desc(desc)
            .modified(is_key_modified(
                "documents_claude_artifacts_mode",
                Some(v.claude_artifacts_mode.as_str()),
            ))
            .stacked()
            .control(w, 3.0 * radios::RADIO_HEIGHT + 2.0 * 4.0),
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (mode, key) in MODES {
                    let checked = v.claude_artifacts_mode == mode;
                    if radios::radio(ui, t_, checked, s_t(key), None, !disabled).clicked() {
                        pick = Some(mode);
                    }
                }
            });
        },
    );
    if let Some(m) = pick.filter(|m| *m != v.claude_artifacts_mode) {
        write(s, DocsWrite::Mode(m));
    }
    if out.reset {
        write(s, DocsWrite::Mode(ClaudeArtifactsMode::PreferDocuments));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coming_back_drops_the_draft_and_its_errors() {
        let mut d = DocsUi {
            requested: true,
            error: Some("e".into()),
            draft: "x".into(),
            draft_error: Some("bad".into()),
            ..DocsUi::default()
        };
        d.remount();
        assert!(!d.requested && d.error.is_none());
        assert!(d.draft.is_empty() && d.draft_error.is_none());
    }

    #[test]
    fn cdn_host_checks_match_the_core_rule() {
        let existing = vec!["unpkg.com".to_string()];
        assert_eq!(check_cdn_host("  ", &existing), Err(HostError::Empty));
        assert_eq!(
            check_cdn_host("https://x.com", &existing),
            Err(HostError::Invalid)
        );
        assert_eq!(check_cdn_host("X.com", &existing), Err(HostError::Invalid));
        assert_eq!(
            check_cdn_host("x.com:443", &existing),
            Err(HostError::Invalid)
        );
        assert_eq!(
            check_cdn_host("localhost", &existing),
            Err(HostError::Invalid)
        );
        assert_eq!(
            check_cdn_host(" unpkg.com ", &existing),
            Err(HostError::Duplicate)
        );
        assert_eq!(
            check_cdn_host(" fonts.example.com ", &existing),
            Ok("fonts.example.com".into())
        );
        assert_eq!(
            unavailable_reason_key(Some(DocumentsUnavailableReason::WebviewHardening)),
            "documents_unavailable_webview"
        );
        assert_eq!(
            unavailable_reason_key(None),
            "documents_unavailable_platform"
        );
    }
}
