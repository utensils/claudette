//! Claude Code's plugin browser. Only explicit actions mutate the selected
//! context or read configuration. Catalog data is shared across the three tabs.

mod cards;
mod configuration;
mod requests;
mod slash;
pub(crate) use slash::open as open_shortcut;
mod stats;

use std::sync::Arc;

use claudette::plugin::PluginScope;
use egui::{Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::{Action as SysAction, kit, send};
use crate::backend::settings::system::Cmd;
use crate::backend::settings::system::claude_plugins::{
    self as backend, Listings, Market, PluginOp, Task,
};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;
use crate::views::Cx;
use crate::views::settings::SettingsAction;
use crate::views::settings::widgets::{self, galley, galley_wrapped, select_width};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Available,
    Installed,
    Marketplaces,
}

#[derive(Debug)]
struct Form {
    scope: PluginScope,
    target: String,
    filter: String,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            scope: PluginScope::User,
            target: String::new(),
            filter: String::new(),
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    pub plugins: Option<Result<Arc<Listings>, String>>,
    pub repo: Option<String>,
    serial: u64,
    pending: Option<requests::Pending>,
    intent: Option<(&'static str, String)>,
    error: Option<String>,
    message: Option<String>,
    tab: Tab,
    available: Form,
    card_heights: cards::Heights,
    markets: Form,
    installed_filter: String,
    expanded: Option<(String, PluginScope)>,
    config: Option<configuration::Editor>,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, opened: bool) {
    let mut st = std::mem::take(&mut s.settings_ui.system.claude_plugins);
    st.show(ui, s, cx.t, opened);
    s.settings_ui.system.claude_plugins = st;
}

impl State {
    fn show(&mut self, ui: &mut Ui, s: &mut AppState, theme: &ThemeTokens, opened: bool) {
        let missing_repo = self
            .repo
            .as_ref()
            .is_some_and(|id| !s.repos.iter().any(|r| &r.id == id));
        if missing_repo && self.pending.is_none() {
            self.set_repo(s, None);
        } else if opened && self.pending.is_none() {
            self.error = None;
            self.message = None;
            self.expanded = None;
            self.config = None;
            self.submit(s, Task::List);
        }
        widgets::section_title(ui, theme, s_t("nav_claude_code_plugins_sentence"));
        kit::description(ui, theme, s_t("ccp_intro"));
        ui.add_space(20.);
        self.toolbar(ui, theme, s);
        ui.add_space(24.);
        let data = self.plugins.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        let error = self
            .plugins
            .as_ref()
            .and_then(|r| r.as_ref().err())
            .or_else(|| data.as_ref().and_then(|d| d.marketplace_error.as_ref()));
        if let Some(e) = error {
            kit::notice(ui, theme, kit::Tone::Error, e);
            if kit::icon_btn(
                ui,
                theme,
                None,
                crate::i18n::t("common", "retry"),
                self.pending.is_none(),
            )
            .clicked()
            {
                self.submit(s, Task::List);
            }
            ui.add_space(12.);
        }
        if let Some((action, target)) = &self.intent {
            let hint = tf(
                "settings",
                "ccp_pending_action",
                &[("action", action), ("target", target)],
            );
            kit::notice(ui, theme, kit::Tone::Note, &kit::strip_tags(&hint));
            ui.add_space(12.);
        }
        if let Some(e) = &self.error {
            kit::notice(ui, theme, kit::Tone::Error, e);
            ui.add_space(12.);
        }
        if let Some(message) = &self.message {
            kit::notice(ui, theme, kit::Tone::Note, message);
            ui.add_space(12.);
        }
        stats::show(ui, theme, self.tab, data.as_deref());
        ui.add_space(4.);
        kit::notice(
            ui,
            theme,
            kit::Tone::Note,
            s_t(match self.tab {
                Tab::Installed => "ccp_installed_note",
                Tab::Available => "ccp_available_note",
                Tab::Marketplaces => "ccp_marketplaces_note",
            }),
        );
        ui.add_space(16.);
        self.filters(ui, theme, s);
        ui.add_space(16.);
        if let Some(data) = data {
            cards::show(ui, theme, self, s, &data);
        } else if self.pending.is_some() {
            kit::description(
                ui,
                theme,
                s_t(match self.tab {
                    Tab::Available => "ccp_loading_catalog",
                    Tab::Installed => "ccp_loading_installed",
                    Tab::Marketplaces => "ccp_loading_marketplaces",
                }),
            );
        } else {
            // A failed listing still says that the view is empty.
            kit::description(
                ui,
                theme,
                s_t(match self.tab {
                    Tab::Available => "ccp_no_available_match",
                    Tab::Installed => "ccp_no_installed_match",
                    Tab::Marketplaces => "ccp_no_marketplaces_match",
                }),
            );
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, theme: &ThemeTokens, s: &mut AppState) {
        let width = ui.available_width();
        let mut options = vec![("", s_t("ccp_global_only"))];
        options.extend(s.repos.iter().map(|r| (r.id.as_str(), r.name.as_str())));
        let labels = options.iter().map(|&(_, l)| l).collect::<Vec<_>>();
        let select_w = select_width(ui, &labels).min(242.).min(width);
        let mut next = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 8.);
            ui.label(
                egui::RichText::new(s_t("ccp_repository_label"))
                    .font(sans(13., Weight::Medium))
                    .color(theme.c.text_primary),
            );
            if let Some(id) = kit::select_enabled(
                ui,
                theme,
                Id::unique("ccp-repo"),
                self.repo.as_deref().unwrap_or(""),
                &options,
                select_w,
                self.pending.is_none(),
            ) {
                next = Some((!id.is_empty()).then(|| id.to_owned()));
            }
            let tabs = [
                (Tab::Available, "ccp_tab_available"),
                (Tab::Installed, "ccp_tab_installed"),
                (Tab::Marketplaces, "ccp_tab_marketplaces"),
            ];
            let group_w = tabs
                .iter()
                .map(|(_, k)| kit::icon_btn_width(ui, None, s_t(k)))
                .sum::<f32>()
                + 16.;
            let remaining = ui.available_size_before_wrap().x;
            if remaining >= group_w + 16. {
                ui.add_space(remaining - group_w - 2.);
            } else if width >= group_w {
                ui.end_row();
            }
            for (tab, key) in tabs {
                if kit::tab(ui, theme, s_t(key), self.tab == tab, true, false).clicked() {
                    self.tab = tab;
                }
            }
        });
        if let Some(repo) = next
            && repo != self.repo
        {
            self.set_repo(s, repo);
        }
    }

    fn filters(&mut self, ui: &mut Ui, theme: &ThemeTokens, s: &mut AppState) {
        let enabled = self.pending.is_none();
        let markets = self.tab == Tab::Marketplaces;
        let width = ui.available_width().min(widgets::INPUT_MIN_W);
        let mut task = None;
        // Keep the whole input frame in the flex row. TextEdit alone
        // reports only the inner text rectangle, excluding its padding.
        let field = |ui: &mut Ui, key: &'static str, buf: &mut String, hint| {
            ui.allocate_ui_with_layout(
                vec2(width, widgets::INPUT_H),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    widgets::text_field(ui, theme, Id::unique(key), buf, s_t(hint), width);
                },
            );
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(12., 8.);
            if self.tab == Tab::Installed {
                field(
                    ui,
                    "ccp-installed",
                    &mut self.installed_filter,
                    "ccp_filter_installed_placeholder",
                );
                if kit::icon_btn(ui, theme, None, s_t("ccp_update_all"), enabled).clicked() {
                    task = Some(Task::Bulk);
                }
            } else {
                let form = if markets {
                    &mut self.markets
                } else {
                    &mut self.available
                };
                let (buf, hint) = if markets {
                    (&mut form.target, "ccp_marketplace_source_placeholder")
                } else {
                    (&mut form.filter, "ccp_search_placeholder")
                };
                field(ui, hint, buf, hint);
                let opts = if markets {
                    [
                        ("user", s_t("ccp_scope_user")),
                        ("project", s_t("ccp_scope_project")),
                        ("local", s_t("ccp_scope_local")),
                    ]
                } else {
                    [
                        ("user", s_t("ccp_install_to_user")),
                        ("project", s_t("ccp_install_to_project")),
                        ("local", s_t("ccp_install_to_local")),
                    ]
                };
                let labels = opts.map(|(_, label)| label);
                let w = select_width(ui, &labels).min(width);
                if let Some(value) = kit::select_enabled(
                    ui,
                    theme,
                    Id::unique(("ccp-scope", markets)),
                    form.scope.as_cli_arg(),
                    &opts,
                    w,
                    enabled,
                ) {
                    form.scope = match value {
                        "project" => PluginScope::Project,
                        "local" => PluginScope::Local,
                        _ => PluginScope::User,
                    };
                }
                if markets && kit::icon_btn(ui, theme, None, s_t("ccp_add"), enabled).clicked() {
                    task = Some(Task::Marketplace(Market::Add {
                        source: form.target.trim().into(),
                        scope: form.scope,
                    }));
                }
            }
            let key = if markets {
                "ccp_update_all"
            } else {
                "ccp_refresh_marketplaces"
            };
            if kit::icon_btn(ui, theme, None, s_t(key), enabled).clicked() {
                task = Some(Task::Marketplace(Market::Update(None)));
            }
        });
        if self.tab != Tab::Installed {
            ui.add_space(12.);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(12., 8.);
                if markets {
                    widgets::text_field(
                        ui,
                        theme,
                        Id::unique("ccp-market-filter"),
                        &mut self.markets.filter,
                        s_t("ccp_filter_marketplaces_placeholder"),
                        width,
                    );
                } else {
                    field(
                        ui,
                        "ccp-target",
                        &mut self.available.target,
                        "ccp_install_target_placeholder",
                    );
                    if kit::icon_btn(ui, theme, None, s_t("ccp_install"), enabled).clicked() {
                        task = Some(Task::Change(
                            PluginOp::Install,
                            self.available.target.trim().into(),
                            self.available.scope,
                        ));
                    }
                }
            });
        }
        if let Some(task) = task {
            self.submit(s, task);
        }
    }
}
