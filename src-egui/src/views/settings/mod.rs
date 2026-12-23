//! The full-window Settings route (`components/settings/`): its own nav
//! (`SettingsSidebar`) replaces the workspace sidebar, the page has the
//! search toolbar, the group eyebrow and the section, and the trademark
//! attribution bar sits under it.

pub(crate) mod a11y;
pub mod appearance;
mod nav;
pub mod registry;
mod search;
pub(crate) mod searchable;
pub mod sections;
#[cfg(test)]
mod tests;
mod toolbar;
pub mod widgets;

use egui::{Id, Rect, ScrollArea, Stroke, Ui, pos2, vec2};

use crate::backend::settings::SettingsUpdate;
use crate::i18n::t;
use crate::state::{Action, AppState};
use crate::views::Cx;

/// The section shown when none was picked (`settingsSection ?? "general"`).
pub const DEFAULT_SECTION: &str = "general";

/// `.page { max-width: 760px }`, `.pageWide { max-width: 1040px }`.
const PAGE_MAX_W: f32 = 760.0;
const PAGE_WIDE_MAX_W: f32 = 1040.0;

/// Settings page state.
#[derive(Debug)]
pub struct SettingsUi {
    /// `settingsSection`: a registry section id or `repo:<id>`.
    pub section: String,
    pub query: String,
    pub modified_only: bool,
    /// Pinned prompts can follow the active repository for this visit.
    repo_scope: bool,
    /// Back returns to the page underneath Settings, including non-chat views.
    pub(super) return_to: crate::state::View,
    last_focus: Option<Id>,
    /// The section drawn last and the frame it was drawn on.
    visit: Option<(String, u64)>,
    scroll_to_top: bool,
    /// Focus the search field on the next frame (opening Settings).
    pub focus_search: bool,
    /// "Edit project prompt": put the cursor in the review prompt.
    pub focus_review_prompt: bool,
    pub user_themes_requested: bool,
    /// User themes loaded by the backend, waiting for the app to take them.
    pub user_themes: Option<Vec<crate::theme::user::UserTheme>>,
    /// A setting to flash once its section renders (search hit).
    pub highlight: Option<String>,
    pub appearance: appearance::AppearanceUi,
    /// Section-group state owned by `sections::*`.
    pub agents: sections::agents::State,
    pub workspace: sections::workspace::State,
    pub system: sections::system::State,
}

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            section: DEFAULT_SECTION.to_string(),
            query: String::new(),
            modified_only: false,
            repo_scope: false,
            return_to: crate::state::View::Dashboard,
            last_focus: None,
            visit: None,
            scroll_to_top: false,
            focus_search: false,
            focus_review_prompt: false,
            user_themes_requested: false,
            user_themes: None,
            highlight: None,
            appearance: Default::default(),
            agents: Default::default(),
            workspace: Default::default(),
            system: Default::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsAction {
    /// Open a section (`setSettingsSection`); leaves search mode.
    Open(String),
    /// Open a section and flash one setting's row (a search hit).
    OpenSetting {
        section: String,
        setting: String,
    },
    /// Put a registry setting back to its default (search results' Reset).
    Reset(String),
    /// Section-group actions. (The agents group applies its own
    /// `Mounted` reset synchronously, so it has no queued variant.)
    Workspace(sections::workspace::Action),
    System(sections::system::Action),
}

/// Show Settings at `section` (palette, `/config`, debug driver).
pub fn open_at(s: &mut AppState, section: &str) {
    sections::workspace::environment::leave(s);
    if s.view != crate::state::View::Settings {
        s.settings_ui.return_to = s.view;
        s.settings_ui.repo_scope = false;
        s.settings_ui.last_focus = None;
    }
    if s.view == crate::state::View::Settings {
        sections::agents::flush_prompt(s);
    }
    s.settings_ui.scroll_to_top = true;
    s.settings_ui.section = section.to_string();
    s.settings_ui.query.clear();
    s.settings_ui.modified_only = false;
    s.settings_ui.focus_search = true;
    s.view = crate::state::View::Settings;
}

pub fn apply(s: &mut AppState, a: SettingsAction) {
    if matches!(
        a,
        SettingsAction::Open(_) | SettingsAction::OpenSetting { .. }
    ) {
        sections::agents::flush_prompt(s);
        sections::workspace::environment::leave(s);
    }
    match a {
        SettingsAction::Open(section) => {
            s.settings_ui.scroll_to_top = true;
            s.settings_ui.section = section;
            s.settings_ui.query.clear();
            s.settings_ui.modified_only = false;
        }
        SettingsAction::OpenSetting { section, setting } => {
            s.settings_ui.scroll_to_top = true;
            s.settings_ui.section = section;
            s.settings_ui.query.clear();
            s.settings_ui.modified_only = false;
            s.settings_ui.pending_highlight(setting);
        }
        SettingsAction::Reset(id) => reset_setting(s, &id),
        SettingsAction::Workspace(a) => sections::workspace::apply(s, a),
        SettingsAction::System(a) => sections::system::apply(s, a),
    }
}

impl SettingsUi {
    fn pending_highlight(&mut self, setting: String) {
        self.highlight = Some(setting);
    }

    /// The React pages load on mount. When `section` comes back into view,
    /// forget that it has loaded so it reads the disk and database again.
    fn draw_section(&mut self, section: &str, frame: u64) {
        let staying = self
            .visit
            .as_ref()
            .is_some_and(|(last, at)| last == section && at + 1 >= frame);
        self.visit = Some((section.to_owned(), frame));
        if staying {
            return;
        }
        let w = &mut self.workspace;
        match section {
            "git" => w.git.requested = false,
            "factories" => {
                w.factories.requested = false;
                w.factories.confirm_delete = None;
                w.factories.silence_error = None;
            }
            "storage" => w.storage.requested = false,
            "notifications" => w.notifications.requested = false,
            "environment" => w.shell.requested = false,
            "appearance" => self.user_themes_requested = false,
            // `EnvPanel` on a repository page.
            _ => {
                if let Some(id) = section.strip_prefix("repo:") {
                    w.env.remove(id);
                }
            }
        }
    }
}

/// `resetRegistrySetting`: write each key's default, then the setting's
/// side effects (the live values the shell holds outside `settings`).
pub fn reset_setting(s: &mut AppState, id: &str) {
    let Some(def) = registry::find_setting(id) else {
        return;
    };
    if !def.resettable {
        return;
    }
    match def.id {
        "ui-font-size" => s.act(Action::SetUiFontSize(crate::theme::UI_FONT_SIZE_DEFAULT)),
        "terminal-font-size" => s.act(Action::Terminal(crate::terminal::TermAction::SetFontSize(
            appearance::TERMINAL_FONT_SIZE_DEFAULT,
        ))),
        "language" => {
            crate::i18n::set_language(crate::i18n::DEFAULT_LANGUAGE);
            s.set_setting("language", crate::i18n::DEFAULT_LANGUAGE);
        }
        _ => {
            for k in def.keys {
                s.set_setting(k.key, k.default);
            }
            sections::after_reset(s, def.id);
        }
    }
}

pub fn apply_update(s: &mut AppState, u: SettingsUpdate) {
    match u {
        // Handled by the app, which owns the theme registry.
        SettingsUpdate::UserThemes(themes) => s.settings_ui.user_themes = Some(themes),
        SettingsUpdate::Agents(u) => sections::agents::apply_update(s, u),
        SettingsUpdate::System(u) => sections::system::apply_update(s, u),
        SettingsUpdate::Workspace(u) => sections::workspace::apply_update(s, u),
    }
}

pub fn close(s: &mut AppState) {
    use crate::state::View;
    sections::workspace::environment::leave(s);
    sections::agents::flush_prompt(s);
    s.view = match s.settings_ui.return_to {
        View::Workspace if s.selected_workspace.is_none() => View::Dashboard,
        View::Portfolio if s.factory.portfolio_repo.is_none() => View::Dashboard,
        View::ScmLists if s.scm.repo.is_none() => View::Dashboard,
        view => view,
    };
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let full = ui.max_rect();
    let mac = cx.chrome.mac_overlay;
    toolbar::handle_escape(ui, s);
    if !s.settings_ui.user_themes_requested {
        s.settings_ui.user_themes_requested = true;
        s.send(crate::backend::Command::Settings(
            crate::backend::settings::SettingsCmd::LoadUserThemes,
        ));
    }

    // `.dragRegion`: the top 38px drag the window on macOS. Registered first
    // so the controls under it win where they overlap.
    if mac {
        let drag = Rect::from_min_size(full.min, vec2(full.width(), 38.0));
        crate::ui::panel_header::drag_region(ui, drag, Id::unique("settings-drag"));
    }

    let counts = registry::modified_count_by_section(&s.settings);
    let total: usize = counts.values().sum();
    let nav_w = (full.width() * 0.32).clamp(148.0, nav::NAV_W);
    let nav_rect = Rect::from_min_size(full.min, vec2(nav_w, full.height()));
    nav::show(ui, s, t_, nav_rect, mac, &counts);

    // Content area: the scroll pane over the attribution bar.
    let content = Rect::from_min_max(pos2(nav_rect.right(), full.top()), full.max);
    let bar = attribution_bar(ui, cx, content);
    let pane = Rect::from_min_max(content.min, pos2(content.right(), bar.top()));

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(pane)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(pane);
    let searching = !s.settings_ui.query.trim().is_empty() || s.settings_ui.modified_only;
    let wide = !searching && s.settings_ui.section == "pinned-prompts";
    let max_w = if wide { PAGE_WIDE_MAX_W } else { PAGE_MAX_W };
    let mut scroll = ScrollArea::vertical()
        .id_salt("settings-content")
        .auto_shrink([false, false]);
    if std::mem::take(&mut s.settings_ui.scroll_to_top) {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    scroll.show(&mut child, |ui| {
        // CSS uses 32px 48px padding and centres a 760/1040px page inside.
        // A Frame margin is i8 and saturates on a wide display. Position the
        // child directly, preserving subpixel centring and the full gutter.
        let width = ui.available_width();
        let inset = ((width - 380.0) * 0.25).clamp(16.0, 48.0);
        let page_w = (width - 2.0 * inset).clamp(1.0, max_w);
        ui.add_space(32.0);
        let rect = Rect::from_min_size(
            ui.next_widget_position() + vec2((width - page_w) * 0.5, 0.0),
            vec2(page_w, ui.available_height()),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.set_width(page_w);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            toolbar::show(ui, s, cx, total, page_w);
            if searching {
                let groups = registry::search(
                    &s.settings_ui.query,
                    &s.settings,
                    s.settings_ui.modified_only,
                );
                if let Some(hit) = search::show(ui, t_, &groups, s.settings_ui.modified_only) {
                    match hit {
                        search::Hit::Open { section, setting } => {
                            let a = match setting {
                                Some(id) => SettingsAction::OpenSetting {
                                    section: section.into(),
                                    setting: id.into(),
                                },
                                None => SettingsAction::Open(section.into()),
                            };
                            s.act(Action::Settings(a));
                        }
                        search::Hit::Reset(id) => {
                            s.act(Action::Settings(SettingsAction::Reset(id.into())))
                        }
                    }
                }
            } else {
                if let Some(group) = registry::group_of_section(&s.settings_ui.section) {
                    widgets::eyebrow(ui, t_, t("settings", group.label_key()));
                }
                if let Some(id) = s.settings_ui.highlight.take() {
                    widgets::set_highlight(ui.ctx(), registry::highlight_targets(&id));
                }
                let section = s.settings_ui.section.clone();
                s.settings_ui
                    .draw_section(&section, ui.ctx().cumulative_frame_nr());
                if !s.settings_ui.user_themes_requested {
                    s.settings_ui.user_themes_requested = true;
                    s.send(crate::backend::Command::Settings(
                        crate::backend::settings::SettingsCmd::LoadUserThemes,
                    ));
                }
                sections::show(ui, s, cx, &section);
            }
        });
        ui.add_space(32.0);
    });
    s.settings_ui.last_focus = ui.memory(|m| m.focused());
}

/// CSS padding 8px 12px, 11px text, centred even when it wraps.
fn attribution_bar(ui: &Ui, cx: &Cx, content: Rect) -> Rect {
    let c = &cx.t.c;
    let mut job = egui::text::LayoutJob::single_section(
        t("settings", "attribution").to_string(),
        egui::TextFormat {
            font_id: crate::theme::fonts::sans(11.0, crate::theme::fonts::Weight::Regular),
            color: c.text_dim,
            line_height: Some(11.0 * widgets::BODY_LINE),
            ..Default::default()
        },
    );
    job.halign = egui::Align::Center;
    job.wrap.max_width = (content.width() - 24.0).max(1.0);
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let rect = Rect::from_min_max(
        pos2(content.left(), content.bottom() - 17.0 - g.size().y),
        content.max,
    );
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 0.0, c.app_bg);
    p.hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0, c.divider),
    );
    p.galley(pos2(rect.center().x, rect.top() + 9.0), g, c.text_dim);
    rect
}
