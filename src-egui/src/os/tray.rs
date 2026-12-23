//! The system tray: the critter icon in the
//! user's `tray_icon_style`, a live tooltip ("2 agents need input") and a
//! menu listing active workspaces by repository with their status, then
//! Open Dashboard, Settings, Show Claudette and Quit.
//!
//! [`model`] is pure (unit-tested) and recomputed from `AppState`; the
//! native tray is rebuilt only when the model changes. macOS and Windows use
//! `tray-icon`; Linux exports a StatusNotifierItem (`tray_sni`). A failed
//! tray creation (no status-bar host) is logged and carried on from.

use claudette::i18n::{Locale, t, t_args};
use claudette::model::WorkspaceStatus;

use crate::state::AppState;
use crate::ui::agent_status::AgentState;

pub const ID_PREFIX: &str = "tray:";
pub const WS_PREFIX: &str = "tray:ws:";
pub const ID_DASHBOARD: &str = "tray:dashboard";
pub const ID_SETTINGS: &str = "tray:settings";
pub const ID_SHOW: &str = "tray:show";
pub const ID_QUIT: &str = "tray:quit";

/// `tray_icon_style`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconStyle {
    Auto,
    Light,
    Dark,
    Color,
}

impl IconStyle {
    pub fn from_setting(v: Option<&str>) -> Self {
        match v {
            Some("light") => Self::Light,
            Some("dark") => Self::Dark,
            Some("color") => Self::Color,
            _ => Self::Auto,
        }
    }

    /// `(png, is_template)`: Auto is the macOS template (the OS tints it),
    /// and the colour variant elsewhere (the black shape vanishes on dark
    /// panels and taskbars).
    pub fn icon(self) -> (&'static [u8], bool) {
        match self {
            Self::Auto if cfg!(target_os = "macos") => (ICON_IDLE, true),
            Self::Auto | Self::Color => (ICON_COLOR, false),
            Self::Light => (ICON_LIGHT, false),
            Self::Dark => (ICON_DARK, false),
        }
    }
}

static ICON_IDLE: &[u8] = include_bytes!("../../../assets/tray-idle.png");
static ICON_LIGHT: &[u8] = include_bytes!("../../../assets/tray-idle-light.png");
static ICON_DARK: &[u8] = include_bytes!("../../../assets/tray-idle-dark.png");
static ICON_COLOR: &[u8] = include_bytes!("../../../assets/tray-idle-color.png");

#[derive(Debug, Clone, PartialEq)]
pub enum TrayItem {
    /// A disabled repository header.
    Header {
        label: String,
    },
    Workspace {
        id: String,
        label: String,
        state: AgentState,
    },
    Action {
        id: &'static str,
        label: String,
    },
    Separator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrayModel {
    pub tooltip: String,
    pub items: Vec<TrayItem>,
    pub style: IconStyle,
    /// Sessions waiting on the user.
    pub attention: usize,
    /// Sessions with a turn in flight.
    pub running: usize,
}

/// `tray_enabled` (default on; only `"false"` hides it).
pub fn enabled(s: &AppState) -> bool {
    s.settings.get("tray_enabled").map(String::as_str) != Some("false")
}

/// The tray's status word for a workspace (`build_tray_menu_with_db`).
fn status(locale: Locale, state: AgentState) -> String {
    t(
        locale,
        match state {
            AgentState::NeedsYou => "status_needs_input",
            AgentState::Plan => "status_needs_input_plan",
            AgentState::Running => "status_running",
            _ => "status_idle",
        },
    )
}

/// Build the tray from the current UI state.
pub fn model(s: &AppState) -> TrayModel {
    let locale = Locale::from_db_value(s.settings.get("language").map(String::as_str));
    let attention = s
        .agents
        .prompts
        .values()
        .filter(|l| {
            l.iter()
                .any(|p| !s.os.muted_prompts.contains(&p.info.tool_use_id))
        })
        .count();
    let running = crate::remote_state::local_turns(s);
    let tooltip = if attention > 0 {
        let key = if attention == 1 {
            "tooltip_needs_input_one"
        } else {
            "tooltip_needs_input_other"
        };
        t_args(locale, key, &[("count", &attention.to_string())])
    } else if running > 0 {
        let key = if running == 1 {
            "tooltip_running_one"
        } else {
            "tooltip_running_other"
        };
        t_args(locale, key, &[("count", &running.to_string())])
    } else {
        t(locale, "tooltip_all_idle")
    };

    // Repositories in sidebar order, each with its active workspaces.
    let mut repos: Vec<&claudette::model::Repository> = s.repos.iter().collect();
    repos.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then(a.name.cmp(&b.name)));
    let mut items = Vec::new();
    for repo in repos {
        let mut list: Vec<&claudette::model::Workspace> = s
            .workspaces
            .iter()
            .filter(|w| w.repository_id == repo.id && w.status == WorkspaceStatus::Active)
            .collect();
        if list.is_empty() {
            continue;
        }
        list.sort_by_key(|w| w.sort_order);
        items.push(TrayItem::Header {
            label: repo.name.clone(),
        });
        for w in list {
            let mut state = s.workspace_state(w);
            if matches!(state, AgentState::NeedsYou | AgentState::Plan)
                && crate::chat_state::waiting_on(&s.agents, Some(&w.id))
                    .iter()
                    .all(|p| s.os.muted_prompts.contains(&p.tool_use_id))
            {
                state = if s.live.values().any(|l| l.workspace_id == w.id) {
                    AgentState::Running
                } else {
                    AgentState::Idle
                };
            }
            items.push(TrayItem::Workspace {
                id: format!("{WS_PREFIX}{}", w.id),
                label: format!("  {}  {}", w.name, status(locale, state)),
                state,
            });
        }
    }
    if !items.is_empty() {
        items.push(TrayItem::Separator);
    }
    items.push(TrayItem::Action {
        id: ID_DASHBOARD,
        label: "Open Dashboard".into(),
    });
    items.push(TrayItem::Action {
        id: ID_SETTINGS,
        label: t(locale, "menu_settings"),
    });
    items.push(TrayItem::Action {
        id: ID_SHOW,
        label: t(locale, "menu_show"),
    });
    items.push(TrayItem::Separator);
    items.push(TrayItem::Action {
        id: ID_QUIT,
        label: t(locale, "menu_quit"),
    });
    TrayModel {
        tooltip,
        items,
        style: IconStyle::from_setting(s.settings.get("tray_icon_style").map(String::as_str)),
        attention,
        running,
    }
}

/// What a tray click asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayClick {
    Workspace(String),
    Dashboard,
    Settings,
    /// Raise the window and jump to the first session needing attention.
    Show,
    Quit,
}

pub fn parse_click(id: &str) -> Option<TrayClick> {
    if let Some(ws) = id.strip_prefix(WS_PREFIX) {
        return Some(TrayClick::Workspace(ws.to_string()));
    }
    Some(match id {
        ID_DASHBOARD => TrayClick::Dashboard,
        ID_SETTINGS => TrayClick::Settings,
        ID_SHOW => TrayClick::Show,
        ID_QUIT => TrayClick::Quit,
        _ => return None,
    })
}

/// Decode a tray PNG into straight RGBA8 (the blocks loader's decoder).
pub fn decode_rgba(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let img = crate::ui::blocks::loader::decode_png(bytes)?;
    let [w, h] = img.resolution();
    Ok((img.as_raw().to_vec(), w as u32, h as u32))
}

#[cfg(any(target_os = "macos", windows))]
pub use native::NativeTray;

#[cfg(any(target_os = "macos", windows))]
mod native {
    use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    use super::{TrayItem, TrayModel, decode_rgba};

    pub struct NativeTray {
        icon: TrayIcon,
        shown: TrayModel,
    }

    fn menu(m: &TrayModel) -> Result<Menu, String> {
        let menu = Menu::new();
        for item in &m.items {
            let r = match item {
                TrayItem::Header { label } => menu.append(&MenuItem::new(label, false, None)),
                TrayItem::Workspace { id, label, .. } => {
                    menu.append(&MenuItem::with_id(id.as_str(), label, true, None))
                }
                TrayItem::Action { id, label } => {
                    menu.append(&MenuItem::with_id(*id, label, true, None))
                }
                TrayItem::Separator => menu.append(&PredefinedMenuItem::separator()),
            };
            r.map_err(|e| e.to_string())?;
        }
        Ok(menu)
    }

    fn icon(m: &TrayModel) -> Result<(Icon, bool), String> {
        let (bytes, template) = m.style.icon();
        let (rgba, w, h) = decode_rgba(bytes)?;
        let icon = Icon::from_rgba(rgba, w, h).map_err(|e| e.to_string())?;
        Ok((icon, template))
    }

    impl NativeTray {
        pub fn new(m: &TrayModel) -> Result<Self, String> {
            let (ic, template) = icon(m)?;
            let icon = TrayIconBuilder::new()
                .with_id("claudette-egui-tray")
                .with_icon(ic)
                .with_icon_as_template(template)
                .with_tooltip(&m.tooltip)
                .with_menu(Box::new(menu(m)?))
                .with_menu_on_left_click(true)
                .build()
                .map_err(|e| e.to_string())?;
            Ok(Self {
                icon,
                shown: m.clone(),
            })
        }

        /// Apply a changed model (menu, tooltip, icon style).
        pub fn update(&mut self, m: &TrayModel) {
            if &self.shown == m {
                return;
            }
            if self.shown.items != m.items
                && let Ok(menu) = menu(m)
            {
                self.icon.set_menu(Some(Box::new(menu)));
            }
            if self.shown.tooltip != m.tooltip {
                let _ = self.icon.set_tooltip(Some(&m.tooltip));
            }
            if self.shown.style != m.style
                && let Ok((ic, template)) = icon(m)
            {
                let _ = self.icon.set_icon_with_as_template(Some(ic), template);
            }
            self.shown = m.clone();
        }
    }
}

#[cfg(test)]
#[path = "tray_tests.rs"]
mod tests;
