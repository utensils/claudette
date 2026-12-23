//! Shared plugin and marketplace cards. When the actions would squeeze
//! the copy, give them a wrapping row below it.
use super::*;
use claudette::plugin::{AvailablePlugin, InstalledPlugin, PluginMarketplace};

enum Click {
    Run(Task),
    Manage(String),
    Configure(String, PluginScope),
}

struct Button {
    label: String,
    click: Click,
    enabled: bool,
}

impl Button {
    fn new(label: impl Into<String>, click: Click) -> Self {
        Self {
            label: label.into(),
            click,
            enabled: true,
        }
    }
}

struct Card<'a> {
    title: &'a str,
    badges: Vec<String>,
    description: std::borrow::Cow<'a, str>,
    meta: String,
    homepage: Option<&'a str>,
    source: Option<&'a str>,
    actions: Vec<Button>,
}

fn source_url(raw: &str) -> Option<reqwest::Url> {
    let base = raw.split_once(" (").map_or(raw, |(s, _)| s).trim();
    if crate::os::clipboard::is_openable_url(base) {
        return reqwest::Url::parse(base).ok();
    }
    let repo = base
        .strip_prefix("github:")
        .unwrap_or(base)
        .trim_end_matches(".git");
    if repo.split('/').count() != 2
        || repo.split('/').any(|s| {
            matches!(s, "" | "." | "..")
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return None;
    }
    reqwest::Url::parse(&format!("https://github.com/{repo}")).ok()
}

fn link_detail(url: &reqwest::Url) -> String {
    let host = url.host_str().unwrap_or("").trim_start_matches("www.");
    let path = url.path().trim_end_matches('/').trim_end_matches(".git");
    if host == "github.com" {
        path.trim_start_matches('/').to_owned()
    } else {
        format!("{host}{path}")
    }
}

impl Card<'_> {
    fn body(&self, ui: &mut Ui, theme: &ThemeTokens) {
        ui.spacing_mut().item_spacing.y = 0.;
        let max = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 8.);
            ui.label(
                egui::RichText::new(self.title)
                    .color(theme.c.text_primary)
                    .font(sans(14., Weight::Medium)),
            );
            for b in &self.badges {
                let g = galley(
                    ui,
                    &b.to_uppercase(),
                    sans(11., Weight::Regular),
                    theme.c.text_dim,
                );
                let bw = g.size().x + 16. + 0.4 * b.chars().count() as f32;
                if bw > max {
                    ui.label(
                        egui::RichText::new(b)
                            .color(theme.c.text_dim)
                            .font(sans(11., Weight::Regular)),
                    );
                    continue;
                }
                let (r, _) = ui.allocate_exact_size(vec2(bw, 18.), Sense::hover());
                kit::pill_badge(ui, theme, r.left(), r.center().y, b);
            }
        });
        ui.add_space(2.);
        kit::description(ui, theme, &self.description);
        if !self.meta.is_empty() {
            ui.add_space(6.);
            kit::text_block(ui, &self.meta, 12., Weight::Regular, theme.c.text_dim, 17.);
        }
        let mut previous = None;
        for (label, raw) in [
            ("ccp_link_homepage", self.homepage),
            ("ccp_link_source", self.source),
        ] {
            let Some(url) = raw.and_then(source_url) else {
                continue;
            };
            let detail = link_detail(&url);
            if previous.as_ref() == Some(&detail) {
                continue;
            }
            ui.add_space(5.);
            let meta = if label == "ccp_link_source" {
                raw.and_then(|s| s.split_once(" ("))
                    .map(|(_, suffix)| format!(" ({suffix}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let text = format!("{}  {detail}{meta}", s_t(label));
            ui.hyperlink_to(
                egui::RichText::new(text)
                    .font(sans(12., Weight::Medium))
                    .color(theme.c.accent_primary),
                url.as_str(),
            );
            previous = Some(detail);
        }
    }

    fn draw(mut self, ui: &mut Ui, theme: &ThemeTokens, enabled: bool) -> Option<Click> {
        let actions_w = self
            .actions
            .iter()
            .map(|b| kit::icon_btn_width(ui, None, &b.label))
            .sum::<f32>()
            + 8. * self.actions.len().saturating_sub(1) as f32;
        let mut clicked = None;
        let mut buttons = |ui: &mut Ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                for (i, b) in self.actions.iter().enumerate() {
                    if kit::icon_btn(ui, theme, None, &b.label, enabled && b.enabled).clicked() {
                        clicked = Some(i);
                    }
                }
            });
        };
        let w = ui.available_width();
        if self.actions.is_empty() || w < actions_w + 264. {
            self.body(ui, theme);
            if !self.actions.is_empty() {
                ui.add_space(12.);
                buttons(ui);
            }
        } else {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.;
                ui.allocate_ui_with_layout(
                    vec2(w - actions_w - 16., 0.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.body(ui, theme);
                    },
                );
                buttons(ui);
            });
        }
        clicked.map(|i| self.actions.swap_remove(i).click)
    }
}

fn available<'a>(p: &'a AvailablePlugin, scope: PluginScope, has_repo: bool) -> Card<'a> {
    let mut badges = vec![p.marketplace.clone()];
    if let Some(category) = &p.category {
        badges.push(category.clone());
    }
    if let Some(version) = &p.version {
        badges.push(format!("v{version}"));
    }
    for (present, key) in [
        (p.installed, "ccp_badge_installed"),
        (p.enabled, "ccp_badge_enabled"),
        (p.update_available, "ccp_badge_update_available"),
    ] {
        if present {
            badges.push(s_t(key).into());
        }
    }
    badges.extend(p.installed_scopes.iter().map(|s| s.as_cli_arg().to_owned()));
    let mut actions = vec![];
    if p.installed {
        actions.push(Button::new(
            s_t("ccp_manage"),
            Click::Manage(p.plugin_id.clone()),
        ));
    }
    if p.installed_scopes
        .iter()
        .all(|&s| backend::requires_repo(s) && s != scope)
    {
        actions.push(Button {
            label: tf(
                "settings",
                "ccp_install_to_scope",
                &[("scope", &scope.as_cli_arg())],
            ),
            click: Click::Run(Task::Change(PluginOp::Install, p.plugin_id.clone(), scope)),
            enabled: !backend::requires_repo(scope) || has_repo,
        });
    }
    let meta = p
        .install_count
        .map(|n| {
            let value = match n {
                0..1000 => n.to_string(),
                1000..10000 => format!("{:.1}k", n as f64 / 1000.),
                _ => format!("{:.0}k", n as f64 / 1000.),
            };
            tf("settings", "ccp_install_count", &[("value", &value)])
        })
        .unwrap_or_default();
    Card {
        title: &p.name,
        badges,
        description: p
            .description
            .as_deref()
            .unwrap_or(s_t("ccp_no_description"))
            .into(),
        meta,
        actions,
        homepage: p.homepage.as_deref(),
        source: Some(&p.source_label),
    }
}

fn installed<'a>(
    p: &'a InstalledPlugin,
    available: Option<&'a AvailablePlugin>,
    in_repo: bool,
) -> Card<'a> {
    let mut badges = vec![
        p.scope.as_cli_arg().into(),
        s_t(if p.enabled {
            "ccp_badge_enabled"
        } else {
            "ccp_badge_disabled"
        })
        .into(),
    ];
    if p.update_available
        && let Some(v) = &p.latest_known_version
    {
        badges.push(tf("settings", "ccp_badge_update_to", &[("version", v)]));
    }
    for (key, count) in [
        ("ccp_badge_commands", p.command_count),
        ("ccp_badge_skills", p.skill_count),
        ("ccp_badge_mcp", p.mcp_servers.len()),
    ] {
        if count > 0 {
            badges.push(tf("settings", key, &[("count", &count)]));
        }
    }
    let mut meta = vec![format!("v{}", p.version)];
    if let Some(v) = &p.latest_known_version
        && !p.update_available
    {
        meta.push(tf("settings", "ccp_meta_latest", &[("version", v)]));
    }
    if in_repo && !backend::requires_repo(p.scope) {
        meta.push(tf(
            "settings",
            "ccp_available_via_scope",
            &[("scope", &p.scope.as_cli_arg())],
        ));
    }
    meta.push(p.install_path.clone());
    let mut actions = vec![];
    let change = |key, op| {
        Button::new(
            s_t(key),
            Click::Run(Task::Change(op, p.plugin_id.clone(), p.scope)),
        )
    };
    if p.scope != PluginScope::Managed {
        actions.push(if p.enabled {
            change("ccp_disable", PluginOp::Disable)
        } else {
            change("ccp_enable", PluginOp::Enable)
        });
    }
    actions.push(change("ccp_update", PluginOp::Update));
    if p.scope != PluginScope::Managed {
        actions.push(change("ccp_uninstall", PluginOp::Uninstall));
    }
    if !p.user_config_schema.is_empty() || p.channels.iter().any(|c| !c.config_schema.is_empty()) {
        actions.push(Button::new(
            s_t("ccp_configure"),
            Click::Configure(p.plugin_id.clone(), p.scope),
        ));
    }
    Card {
        title: &p.plugin_id,
        badges,
        description: p
            .description
            .as_deref()
            .unwrap_or(s_t("ccp_no_description"))
            .into(),
        meta: meta.join(" · "),
        actions,
        homepage: available.and_then(|a| a.homepage.as_deref()),
        source: available.map(|a| a.source_label.as_str()),
    }
}

fn market(p: &PluginMarketplace) -> Card<'_> {
    let mut badges: Vec<_> = p.scope.map(|s| s.as_cli_arg().into()).into_iter().collect();
    badges.push(p.source_kind.clone());
    let actions = vec![
        Button::new(
            s_t("ccp_update"),
            Click::Run(Task::Marketplace(Market::Update(Some(p.name.clone())))),
        ),
        Button::new(
            s_t("ccp_remove"),
            Click::Run(Task::Marketplace(Market::Remove(p.name.clone()))),
        ),
    ];
    Card {
        title: &p.name,
        badges,
        description: if source_url(&p.source_label).is_some() {
            tf(
                "settings",
                "ccp_marketplace_source_kind",
                &[("kind", &p.source_kind)],
            )
            .into()
        } else {
            p.source_label.as_str().into()
        },
        meta: p.install_location.clone().unwrap_or_default(),
        actions,
        homepage: None,
        source: Some(&p.source_label),
    }
}

fn handle(st: &mut State, s: &mut AppState, data: &Listings, click: Click) {
    match click {
        Click::Manage(id) => {
            st.tab = Tab::Installed;
            st.installed_filter = id.clone();
            let entry = data
                .catalog
                .installed
                .iter()
                .filter(|p| p.plugin_id == id)
                .min_by_key(|p| match p.scope {
                    PluginScope::Managed => 0,
                    PluginScope::User => 1,
                    PluginScope::Project => 2,
                    PluginScope::Local => 3,
                });
            if let Some(p) = entry
                && (!p.user_config_schema.is_empty()
                    || p.channels.iter().any(|c| !c.config_schema.is_empty()))
            {
                st.expanded = Some((id.clone(), p.scope));
                st.config = None;
                st.submit(s, Task::Configure(id));
            }
        }
        Click::Configure(id, scope) => {
            st.config = None;
            if st
                .expanded
                .as_ref()
                .is_some_and(|(key, prev)| *key == id && *prev == scope)
            {
                st.expanded = None;
            } else {
                st.expanded = Some((id.clone(), scope));
                st.submit(s, Task::Configure(id));
            }
        }
        Click::Run(task) => {
            let (key, body) = match &task {
                Task::Change(PluginOp::Uninstall, id, _) => ("ccp_uninstall", id.clone()),
                Task::Marketplace(Market::Remove(name)) => ("ccp_remove", name.clone()),
                _ => {
                    st.submit(s, task);
                    return;
                }
            };
            s.confirm = Some(crate::ui::modal::Confirm {
                title: s_t(key).into(),
                body,
                confirm: s_t(key).into(),
                danger: true,
                action: Action::Settings(SettingsAction::System(SysAction::ConfirmPlugin {
                    task,
                    repo: st.repo.clone(),
                })),
            });
        }
    }
}

/// Keep measurements for one catalog only. Filtering retains the original
/// indices, so a search doesn't need to measure every result again.
#[derive(Debug, Default)]
pub(super) struct Heights {
    key: Option<Id>,
    heights: Vec<f32>,
}

impl Heights {
    fn prepare(&mut self, ui: &Ui, scope: PluginScope, count: usize) {
        let key = Id::unique((
            "plugin-card-heights",
            ui.available_width().to_bits(),
            ui.pixels_per_point().to_bits(),
            crate::i18n::language(),
            scope.as_cli_arg(),
        ));
        if self.key != Some(key) {
            self.key = Some(key);
            self.heights.clear();
        }
        self.heights.resize(count, 0.);
    }

    fn row(&mut self, ui: &mut Ui, index: usize, draw: impl FnOnce(&mut Ui)) {
        let start = ui.cursor().min;
        let height = &mut self.heights[index];
        let rect = Rect::from_min_size(start, vec2(ui.available_width(), *height));
        if *height > 0. && !ui.is_rect_visible(rect) {
            ui.add_space(*height);
            ui.skip_ahead_auto_ids(1); // the card's push_id
        } else {
            draw(ui);
            *height = ui.cursor().min.y - start.y;
        }
    }
}

pub(super) fn show(
    ui: &mut Ui,
    theme: &ThemeTokens,
    st: &mut State,
    s: &mut AppState,
    data: &Listings,
) {
    let mut click = None;
    let mut any = false;
    let can_click = st.pending.is_none();
    let mut paint = |ui: &mut Ui, id: &str, card: Card<'_>, scope: Option<PluginScope>| {
        let expanded = st
            .expanded
            .as_ref()
            .is_some_and(|(key, selected)| key == id && Some(*selected) == scope);
        ui.push_id((id, scope.map(PluginScope::as_cli_arg)), |ui| {
            let w = ui.available_width();
            egui::Frame::NONE
                .fill(crate::ui::primitives::lerp_color(
                    theme.c.app_bg,
                    theme.c.sidebar_bg,
                    0.78,
                ))
                .stroke(Stroke::new(
                    1.,
                    if expanded {
                        theme.c.accent_primary
                    } else {
                        theme.c.divider
                    },
                ))
                .corner_radius(radius(10.))
                .inner_margin(16)
                .show(ui, |ui| {
                    ui.set_width((w - 34.).max(1.));
                    ui.spacing_mut().item_spacing.y = 0.;
                    if let Some(c) = card.draw(ui, theme, can_click) {
                        click = Some(c);
                    }
                    if expanded {
                        if let Some(editor) = &mut st.config {
                            if let Some(task) = editor.show(ui, theme, id, can_click) {
                                click = Some(Click::Run(task));
                            }
                        } else if !can_click {
                            kit::description(ui, theme, s_t("ccp_loading_configuration"));
                        }
                    }
                });
        });
        ui.add_space(12.);
    };
    let catalog = &data.catalog;
    let matches = |query: &str, terms: &[&str]| {
        query.is_empty() || terms.iter().any(|s| s.to_lowercase().contains(query))
    };
    let empty = match st.tab {
        Tab::Available => {
            let filter = st.available.filter.trim().to_lowercase();
            st.card_heights
                .prepare(ui, st.available.scope, catalog.available.len());
            for (index, p) in catalog.available.iter().enumerate() {
                if matches(
                    &filter,
                    &[
                        &p.name,
                        &p.plugin_id,
                        &p.marketplace,
                        &p.source_label,
                        p.homepage.as_deref().unwrap_or(""),
                        p.description.as_deref().unwrap_or(""),
                        p.category.as_deref().unwrap_or(""),
                    ],
                ) {
                    any = true;
                    st.card_heights.row(ui, index, |ui| {
                        paint(
                            ui,
                            &p.plugin_id,
                            available(p, st.available.scope, st.repo.is_some()),
                            None,
                        );
                    });
                }
            }
            "ccp_no_available_match"
        }
        Tab::Installed => {
            for p in &catalog.installed {
                if backend::matches(p, &st.installed_filter) {
                    let available = catalog
                        .available
                        .iter()
                        .find(|a| a.plugin_id == p.plugin_id);
                    any = true;
                    paint(
                        ui,
                        &p.plugin_id,
                        installed(p, available, st.repo.is_some()),
                        Some(p.scope),
                    );
                }
            }
            "ccp_no_installed_match"
        }
        Tab::Marketplaces => {
            let filter = st.markets.filter.trim().to_lowercase();
            for p in &data.marketplaces {
                if matches(&filter, &[&p.name, &p.source_label, &p.source_kind]) {
                    any = true;
                    paint(ui, &p.name, market(p), None);
                }
            }
            "ccp_no_marketplaces_match"
        }
    };
    if !any {
        kit::description(ui, theme, s_t(empty));
    }
    if let Some(click) = click {
        handle(st, s, data, click);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_skips_only_measured_rows_and_preserves_scroll_extent_and_ids() {
        let ctx = egui::Context::default();
        let mut cache = Heights::default();
        let mut render = |width: f32, rows: &[usize], scope| {
            let mut result = None;
            let mut frame = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                let top = ui.cursor().min;
                ui.set_clip_rect(Rect::from_min_size(top, vec2(width, 55.)));
                cache.prepare(ui, scope, 30);
                let mut rendered = Vec::new();
                for &i in rows {
                    cache.row(ui, i, |ui| {
                        rendered.push(i);
                        ui.push_id(i, |ui| {
                            ui.allocate_space(vec2(width, 30. + i as f32));
                        });
                        ui.add_space(12.);
                    });
                }
                result = Some((rendered, ui.cursor().min.y, ui.next_auto_id()));
            });
            frame.textures_delta.clear();
            result.unwrap()
        };
        let rows = (0..30).collect::<Vec<_>>();
        let (first, extent, id) = render(500., &rows, PluginScope::User);
        assert_eq!(first, rows);
        let (visible, cached_extent, cached_id) = render(500., &rows, PluginScope::User);
        assert_eq!(visible, [0, 1]);
        assert_eq!(cached_extent, extent);
        assert_eq!(cached_id, id);
        assert_eq!(render(500., &[29, 15, 20], PluginScope::User).0, [29]);
        assert_eq!(render(250., &rows, PluginScope::User).0, rows);
        assert_eq!(render(250., &rows, PluginScope::Project).0, rows);
    }
}
