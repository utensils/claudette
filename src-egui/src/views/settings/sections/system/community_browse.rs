//! Community › Browse: kind
//! filters, the signed registry's commit, and a card per contribution with
//! Install, or Installed + Uninstall.

use egui::{Color32, CursorIcon, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::community::{header, row_card};
use super::{Action as SysAction, kit, send};
use crate::backend::settings::system::Cmd;
use crate::backend::settings::system::community::Installed;
use crate::backend::settings::system::community_net::{BrowseEntry, safe_hex};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{Button, ButtonVariant, paint_focus_ring, radius};

/// `KIND_FILTERS`.
pub const FILTERS: [(&str, &str); 5] = [
    ("all", "community_filter_all"),
    ("theme", "community_filter_themes"),
    ("plugin:scm", "community_filter_scm"),
    ("plugin:env-provider", "community_filter_env_providers"),
    ("plugin:language-grammar", "community_filter_languages"),
];

#[derive(Debug, Default)]
pub struct Browse {
    /// Installed tab instead of Browse (React opens on Browse).
    pub installed_tab: bool,
    pub fetching: bool,
    /// `None` until the first fetch returns.
    pub registry: Option<Result<(Vec<BrowseEntry>, String), String>>,
    pub filter: String,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

pub fn filtered<'a>(entries: &'a [BrowseEntry], filter: &str) -> Vec<&'a BrowseEntry> {
    entries
        .iter()
        .filter(|e| filter.is_empty() || filter == "all" || e.kind == filter)
        .collect()
}

/// `.filter` / `.filterActive`: an 11px pill.
fn filter_pill(ui: &mut Ui, t: &ThemeTokens, label: &str, on: bool) -> Response {
    let font = sans(11.0, Weight::Regular);
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 22.0, 24.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let accent = t.c.accent_primary;
    let (bg, border, fg) = if on {
        (
            t.c.accent_bg,
            crate::ui::primitives::lerp_color(t.c.divider, accent, 0.5),
            accent,
        )
    } else if resp.hovered() {
        (Color32::TRANSPARENT, accent, accent)
    } else {
        (Color32::TRANSPARENT, t.c.divider, t.c.text_muted)
    };
    ui.painter().rect(
        rect,
        radius(12.0),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, 12.0, t);
    }
    resp
}

/// `.regSha`: at the right of the filter row, the commit in a code chip.
fn registry_sha(ui: &Ui, t: &ThemeTokens, row: Rect, sha: &str) {
    let p = ui.painter();
    let code = p.layout_no_wrap(
        sha.to_string(),
        mono(12.5, Weight::Regular),
        t.c.text_primary,
    );
    let chip = Rect::from_min_size(
        pos2(
            row.left() + ui.available_width() - code.size().x - 12.0,
            row.center().y - 9.25,
        ),
        vec2(code.size().x + 12.0, 18.5),
    );
    p.rect_filled(chip, radius(3.0), t.c.hover_bg);
    p.galley(chip.center() - code.size() / 2.0, code, t.c.text_primary);
    p.text(
        pos2(chip.left() - 4.0, chip.center().y),
        egui::Align2::RIGHT_CENTER,
        s_t("community_registry_at"),
        sans(11.0, Weight::Regular),
        t.c.text_dim,
    );
}

/// `.primaryButton`: a 24px accent fill.
fn install_button(ui: &mut Ui, t: &ThemeTokens, label: &str, enabled: bool) -> Response {
    let alpha = if enabled { 1.0 } else { 0.6 };
    let fg = t.c.on_accent.gamma_multiply(alpha);
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), sans(11.0, Weight::Medium), fg);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 24.0, 24.0), sense);
    ui.painter()
        .rect_filled(rect, radius(6.0), t.c.accent_primary.gamma_multiply(alpha));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, 6.0, t);
    }
    resp
}

pub fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t_: &ThemeTokens,
    installed: &[Installed],
    busy: Option<&str>,
    loading: bool,
) {
    let b = &mut s.settings_ui.system.community.browse;
    if b.filter.is_empty() {
        b.filter = "all".into();
    }
    let sha = b
        .registry
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map(|(_, sha)| sha.chars().take(7).collect::<String>());
    let filter_row = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (id, key) in FILTERS {
            if filter_pill(ui, t_, s_t(key), b.filter == id).clicked() {
                b.filter = id.to_string();
            }
        }
    });
    if let Some(sha) = &sha {
        registry_sha(ui, t_, filter_row.response.rect, sha);
    }
    ui.add_space(4.0);
    let entries = match &b.registry {
        None => {
            kit::hint(ui, t_, s_t("community_loading_registry"));
            return;
        }
        Some(Err(e)) => {
            kit::error(ui, t_, e);
            return;
        }
        Some(Ok((entries, _))) => entries.clone(),
    };
    let filter = b.filter.clone();
    let shown = filtered(&entries, &filter);
    if shown.is_empty() {
        let k = if loading {
            "community_loading_registry"
        } else {
            "community_no_match"
        };
        kit::hint(ui, t_, s_t(k));
        return;
    }
    let mut act: Option<Cmd> = None;
    for e in shown {
        let key = format!("{}:{}", e.kind, e.ident);
        let is_installed = installed
            .iter()
            .any(|i| i.kind == e.kind && i.ident == e.ident);
        let is_busy = busy == Some(key.as_str());
        row_card(ui, t_, |ui| {
            ui.horizontal(|ui| {
                if let Some(c) = e.accent.as_deref().and_then(safe_hex) {
                    let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(r, 3.0, c);
                }
                let mut metas = vec![format!("v{}", e.version)];
                if !e.author.is_empty() {
                    metas.push(format!(
                        "· {}",
                        tf("settings", "community_by_author", &[("author", &e.author)])
                    ));
                }
                if !e.license.is_empty() {
                    metas.push(format!("· {}", e.license));
                }
                header(ui, t_, &e.display_name, &metas);
            });
            kit::text_block(
                ui,
                &e.description,
                12.0,
                Weight::Regular,
                t_.c.text_muted,
                18.0,
            );
            if !e.required_clis.is_empty() {
                let line = format!(
                    "{} {}",
                    s_t("community_requires_cli"),
                    e.required_clis.join(", ")
                );
                kit::text_block(ui, &line, 12.0, Weight::Regular, t_.c.text_dim, 18.0);
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if is_installed {
                    ui.label(
                        egui::RichText::new(s_t("community_installed_badge"))
                            .size(11.0)
                            .color(t_.c.status_running),
                    );
                    let label = if is_busy {
                        s_t("community_removing")
                    } else {
                        s_t("community_uninstall")
                    };
                    if Button::new(label)
                        .variant(ButtonVariant::Destructive)
                        .small()
                        .enabled(busy.is_none())
                        .show(ui, t_)
                        .clicked()
                    {
                        act = Some(Cmd::CommunityUninstall {
                            kind: e.kind.clone(),
                            ident: e.ident.clone(),
                        });
                    }
                } else {
                    let label = if is_busy {
                        s_t("community_installing")
                    } else {
                        s_t("community_install")
                    };
                    if install_button(ui, t_, label, busy.is_none()).clicked() {
                        act = Some(Cmd::CommunityInstall {
                            kind: e.kind.clone(),
                            ident: e.ident.clone(),
                        });
                    }
                }
            });
        });
        ui.add_space(10.0);
    }
    if let Some(c) = act {
        run(s, c);
    }
}

fn run(s: &mut AppState, c: Cmd) {
    s.settings_ui.system.community.error = None;
    match c {
        // Also drops the plugin's settings from the loaded map.
        Cmd::CommunityUninstall { kind, ident } => {
            super::apply(s, SysAction::CommunityUninstall { kind, ident });
        }
        Cmd::CommunityInstall { kind, ident } => {
            s.settings_ui.system.community.busy = Some(format!("{kind}:{ident}"));
            send(s, Cmd::CommunityInstall { kind, ident });
        }
        c => send(s, c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_uninstall_drops_the_plugin_settings() {
        let mut s = AppState::default();
        s.settings
            .insert("plugin:demo:enabled".into(), "false".into());
        run(
            &mut s,
            Cmd::CommunityUninstall {
                kind: "plugin:scm".into(),
                ident: "demo".into(),
            },
        );
        assert!(!s.settings.contains_key("plugin:demo:enabled"));
        assert_eq!(
            s.settings_ui.system.community.busy.as_deref(),
            Some("plugin:scm:demo")
        );
    }
}
