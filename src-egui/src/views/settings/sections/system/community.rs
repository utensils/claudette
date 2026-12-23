//! System › Community: pending capability
//! re-consents, then the Browse tab (the minisign-verified registry,
//! `community_browse`) and the Installed tab (themes and plugins installed
//! from the registry, with Uninstall behind a confirm). Refresh re-fetches
//! the registry and re-reads the local installs.

use egui::{Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::{Action as SysAction, kit, send};
use crate::backend::settings::system::Cmd;
use crate::backend::settings::system::community::{Installed, PendingReconsent};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::{Button, ButtonVariant, lerp_color, radius};
use crate::views::Cx;
use crate::views::settings::SettingsAction;
use crate::views::settings::widgets::{self, galley};

const REPO_URL: &str = "https://github.com/utensils/claudette-community";

#[derive(Debug, Default)]
pub struct State {
    pub installed: Option<Vec<Installed>>,
    pub pending: Vec<PendingReconsent>,
    pub loading: bool,
    pub error: Option<String>,
    /// `kind:ident` (or `reconsent:ident`) while an action runs.
    pub busy: Option<String>,
    pub browse: super::community_browse::Browse,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

/// `formatDate`: the ISO timestamp as local date and time.
pub fn format_date(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| iso.to_string())
}

fn refresh(s: &mut AppState) {
    let st = &mut s.settings_ui.system.community;
    st.loading = true;
    st.browse.fetching = true;
    st.error = None;
    send(s, Cmd::LoadCommunity);
    send(s, Cmd::CommunityRegistry);
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, opened: bool) {
    let t_ = cx.t;
    if opened {
        let b = &mut s.settings_ui.system.community.browse;
        (b.installed_tab, b.filter) = (false, "all".into());
        refresh(s);
    }
    widgets::section_title(ui, t_, s_t("nav_community"));
    description(ui, t_);

    let pending = s.settings_ui.system.community.pending.clone();
    let busy = s.settings_ui.system.community.busy.clone();
    if !pending.is_empty() {
        ui.add_space(8.0);
        for p in &pending {
            reconsent_card(ui, s, t_, p, busy.as_deref());
            ui.add_space(10.0);
        }
    }

    // `.tabRow`: Browse | Installed (n) … Refresh, divider under.
    ui.add_space(24.0);
    let st = &s.settings_ui.system.community;
    let loading = st.loading || st.browse.fetching;
    let count = s
        .settings_ui
        .system
        .community
        .installed
        .as_ref()
        .map_or(0, Vec::len);
    let row_w = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let b = &mut s.settings_ui.system.community.browse;
        if kit::tab(
            ui,
            t_,
            s_t("community_tab_browse"),
            !b.installed_tab,
            true,
            true,
        )
        .clicked()
        {
            b.installed_tab = false;
        }
        let label = if count > 0 {
            format!("{}  {count}", s_t("community_installed"))
        } else {
            s_t("community_installed").to_string()
        };
        if kit::tab(ui, t_, &label, b.installed_tab, true, true).clicked() {
            b.installed_tab = true;
        }
        let refresh_label = if loading {
            s_t("community_refreshing")
        } else {
            s_t("community_refresh")
        };
        let g = galley(
            ui,
            refresh_label,
            sans(11.0, Weight::Regular),
            t_.c.text_muted,
        );
        let bw = g.size().x + 22.0;
        let used = ui.min_rect().width();
        ui.add_space((row_w - used - bw - 4.0).max(0.0));
        let sense = if loading {
            Sense::hover()
        } else {
            Sense::click()
        };
        let (r, resp) = ui.allocate_exact_size(vec2(bw, 24.0), sense);
        let hovered = !loading && resp.hovered();
        let fg = if hovered {
            t_.c.accent_primary
        } else {
            t_.c.text_muted
        }
        .gamma_multiply(if loading { 0.6 } else { 1.0 });
        ui.painter().rect(
            r,
            radius(6.0),
            egui::Color32::TRANSPARENT,
            Stroke::new(
                1.0,
                if hovered {
                    t_.c.accent_primary
                } else {
                    t_.c.divider
                },
            ),
            StrokeKind::Inside,
        );
        ui.painter().galley(
            pos2(r.left() + 11.0, r.center().y - g.size().y / 2.0),
            g,
            fg,
        );
        if resp.clicked() {
            refresh(s);
        }
    });
    ui.add_space(8.0);
    let (line, _) = ui.allocate_exact_size(vec2(row_w, 1.0), Sense::hover());
    ui.painter().hline(
        line.x_range(),
        line.center().y,
        Stroke::new(1.0, t_.c.divider),
    );

    if let Some(e) = s.settings_ui.system.community.error.clone() {
        kit::error(ui, t_, &e);
    }
    let installed = s
        .settings_ui
        .system
        .community
        .installed
        .clone()
        .unwrap_or_default();
    if !s.settings_ui.system.community.browse.installed_tab {
        super::community_browse::show(ui, s, t_, &installed, busy.as_deref(), loading);
        return;
    }
    if installed.is_empty() && !loading {
        kit::text_block(
            ui,
            s_t("community_nothing_installed"),
            12.0,
            Weight::Regular,
            t_.c.text_muted,
            18.0,
        );
        return;
    }
    for item in &installed {
        installed_card(ui, s, t_, item, busy.as_deref());
        ui.add_space(10.0);
    }
}

/// `community_description` with its `<repo>` link.
fn description(ui: &mut Ui, t: &ThemeTokens) {
    let raw = s_t("community_description");
    let (before, link, after) = match (raw.find("<repo>"), raw.find("</repo>")) {
        (Some(a), Some(b)) if b > a => (&raw[..a], &raw[a + 6..b], &raw[b + 7..]),
        _ => (raw, "", ""),
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let font = sans(13.0, Weight::Regular);
        // One line box for all three runs, so wraps after the link keep it.
        let line = Some(20.0);
        ui.label(
            egui::RichText::new(before)
                .line_height(line)
                .font(font.clone())
                .color(t.c.text_muted),
        );
        if !link.is_empty() {
            let r = ui
                .add(
                    egui::Label::new(
                        egui::RichText::new(link)
                            .line_height(line)
                            .font(font.clone())
                            .color(t.c.accent_primary),
                    )
                    .sense(Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(REPO_URL));
            }
        }
        ui.label(
            egui::RichText::new(after)
                .line_height(line)
                .font(font)
                .color(t.c.text_muted),
        );
    });
}

/// A `.row` card: `--sidebar-bg` at 78% over the page, 8px radius,
/// `padding: 12px 14px`, 8px gaps.
pub(super) fn row_card(ui: &mut Ui, t: &ThemeTokens, add: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let start = ui.cursor().min;
    let bg = ui.painter().add(egui::Shape::Noop);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                start + vec2(14.0, 12.0),
                vec2(w - 28.0, f32::INFINITY),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing = vec2(6.0, 8.0);
    add(&mut child);
    let h = child.min_rect().height() + 24.0;
    let rect = Rect::from_min_size(start, vec2(w, h));
    ui.painter().set(
        bg,
        egui::epaint::RectShape::new(
            rect,
            radius(8.0),
            lerp_color(t.c.app_bg, t.c.sidebar_bg, 0.78),
            Stroke::new(1.0, t.c.divider),
            StrokeKind::Inside,
        ),
    );
    ui.allocate_exact_size(vec2(w, h), Sense::hover());
}

fn meta_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.label(
        egui::RichText::new(s)
            .font(sans(12.0, Weight::Regular))
            .color(t.c.text_muted),
    );
}

pub(super) fn header(ui: &mut Ui, t: &ThemeTokens, name: &str, metas: &[String]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            egui::RichText::new(name)
                .font(sans(13.0, Weight::SemiBold))
                .color(t.c.text_primary),
        );
        for m in metas {
            meta_label(ui, t, m);
        }
    });
}

fn reconsent_card(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    p: &PendingReconsent,
    busy: Option<&str>,
) {
    let is_busy = busy == Some(&format!("reconsent:{}", p.ident));
    let mut approve = false;
    let mut uninstall = false;
    row_card(ui, t, |ui| {
        header(
            ui,
            t,
            &p.display_name,
            &[s_t("community_needs_reconsent").to_string()],
        );
        kit::text_block(
            ui,
            s_t("community_reconsent_description"),
            13.0,
            Weight::Regular,
            t.c.text_muted,
            19.5,
        );
        let granted = if p.granted.is_empty() {
            s_t("community_none").to_string()
        } else {
            p.granted.join(", ")
        };
        kit::text_block(
            ui,
            &format!("{} {granted}", s_t("community_already_approved")),
            12.0,
            Weight::Regular,
            t.c.text_muted,
            18.0,
        );
        kit::text_block(
            ui,
            &format!(
                "{} {}",
                s_t("community_new_capabilities"),
                p.missing.join(", ")
            ),
            12.0,
            Weight::Regular,
            t.c.text_muted,
            18.0,
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let label = if is_busy {
                s_t("community_approving")
            } else {
                s_t("community_approve")
            };
            approve = Button::primary(label)
                .small()
                .enabled(!is_busy)
                .show(ui, t)
                .clicked();
            uninstall = Button::new(s_t("community_uninstall"))
                .variant(ButtonVariant::Destructive)
                .small()
                .enabled(!is_busy)
                .show(ui, t)
                .clicked();
        });
    });
    if approve {
        s.settings_ui.system.community.busy = Some(format!("reconsent:{}", p.ident));
        send(
            s,
            Cmd::CommunityApprove {
                ident: p.ident.clone(),
            },
        );
    }
    if uninstall {
        confirm_uninstall(s, &p.kind, &p.ident, &p.display_name);
    }
}

fn confirm_uninstall(s: &mut AppState, kind: &str, ident: &str, name: &str) {
    s.confirm = Some(crate::ui::modal::Confirm {
        title: s_t("community_uninstall").to_string(),
        body: name.to_string(),
        confirm: s_t("community_uninstall").to_string(),
        danger: true,
        action: Action::Settings(SettingsAction::System(SysAction::CommunityUninstall {
            kind: kind.to_string(),
            ident: ident.to_string(),
        })),
    });
}

fn installed_card(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    i: &Installed,
    busy: Option<&str>,
) {
    let is_busy = busy == Some(&format!("{}:{}", i.kind, i.ident));
    let mut uninstall = false;
    row_card(ui, t, |ui| {
        let mut metas = vec![format!("v{}", i.version)];
        if !i.author.is_empty() {
            metas.push(format!(
                "· {}",
                tf("settings", "community_by_author", &[("author", &i.author)])
            ));
        }
        if !i.license.is_empty() {
            metas.push(format!("· {}", i.license));
        }
        metas.push(format!("· {}", i.kind));
        header(ui, t, &i.display_name, &metas);
        let hash: String = i.sha256.chars().take(12).collect();
        let meta = kit::strip_tags(&tf(
            "settings",
            "community_installed_meta",
            &[("date", &format_date(&i.installed_at)), ("hash", &hash)],
        ));
        kit::text_block(ui, &meta, 12.0, Weight::Regular, t.c.text_muted, 18.0);
        let label = if is_busy {
            s_t("community_removing")
        } else {
            s_t("community_uninstall")
        };
        uninstall = Button::new(label)
            .variant(ButtonVariant::Destructive)
            .small()
            .enabled(!is_busy)
            .show(ui, t)
            .clicked();
    });
    if uninstall {
        confirm_uninstall(s, &i.kind, &i.ident, &i.display_name);
    }
}
