//! Theme engine: the 14 built-in themes from `theme.css`, typography, and
//! the egui `Style` they drive.

pub mod css;
pub mod fields;
pub mod fonts;
#[cfg(claudette_glyph_bridge)]
pub mod glyph;
pub mod motion;
pub mod script_fonts;
pub mod system_fonts;
pub mod tokens;
pub mod user;
pub mod visuals;

use std::sync::Arc;

pub use tokens::ThemeTokens;

use egui::Color32;

/// Display metadata for a built-in theme (as listed in
/// `assets/ui/themes/index.ts`, including its order: the two defaults pinned, then alphabetical).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub dark: bool,
}

pub const BUILTIN_THEMES: [ThemeMeta; 14] = [
    meta(
        "default-dark",
        "Default Dark",
        "Claudette's signature theme — coral on warm charcoal",
        true,
    ),
    meta(
        "default-light",
        "Default Light",
        "Cream paper with deep coral accents",
        false,
    ),
    meta(
        "brink",
        "Brink",
        "Mid-tone warm chrome with Ristretto-style gold accent",
        true,
    ),
    meta(
        "high-contrast",
        "High Contrast",
        "Maximum legibility with cyan accent",
        true,
    ),
    meta(
        "jellybeans",
        "Jellybeans",
        "Dark Vim-inspired palette with cool slate accent",
        true,
    ),
    meta(
        "jellybeans-muted",
        "Jellybeans Muted",
        "Softer, desaturated take on Jellybeans",
        true,
    ),
    meta(
        "midnight-blue",
        "Midnight Blue",
        "Cool blue-tinted dark theme",
        true,
    ),
    meta(
        "rose-pine",
        "Rosé Pine",
        "Soho-vibes dark with iris accent",
        true,
    ),
    meta(
        "rose-pine-dawn",
        "Rosé Pine Dawn",
        "Rosé Pine light — cream parchment with iris accent",
        false,
    ),
    meta(
        "rose-pine-moon",
        "Rosé Pine Moon",
        "Rosé Pine on warmer navy base",
        true,
    ),
    meta("sidekick", "Sidekick", "Deep ink with violet", true),
    meta(
        "solarized-dark",
        "Solarized Dark",
        "Schoonover's canonical dark with blue accent",
        true,
    ),
    meta(
        "solarized-light",
        "Solarized Light",
        "Solarized inverted monotones with identical accents",
        false,
    ),
    meta(
        "warm-ember",
        "Warm Ember",
        "Warm amber-toned dark theme",
        true,
    ),
];

const fn meta(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    dark: bool,
) -> ThemeMeta {
    ThemeMeta {
        id,
        name,
        description,
        dark,
    }
}

pub const DEFAULT_DARK: &str = "default-dark";
pub const DEFAULT_LIGHT: &str = "default-light";

pub fn theme_meta(id: &str) -> Option<&'static ThemeMeta> {
    BUILTIN_THEMES.iter().find(|m| m.id == id)
}

/// `theme_mode` app setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub fn parse(s: &str) -> Self {
        match s {
            "light" => Self::Light,
            "system" => Self::System,
            _ => Self::Dark,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }
}

pub(crate) fn mix(a: Color32, b: Color32, a_weight: f32) -> Color32 {
    let ch = |x: u8, y: u8| (x as f32 * a_weight + y as f32 * (1.0 - a_weight)).round() as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

/// On macOS the sidebars are painted at 88% opacity
/// and the center and content at 92%, over
/// the theme's opaque app background (theme.css), so both center layers
/// resolve to that same color. Blend the header over it too. Work in the
/// original sRGB tokens and let Metal convert to the display profile.
pub fn mac_composited(t: &ThemeTokens) -> ThemeTokens {
    let mut out = t.clone();
    out.c.sidebar_bg = mix(t.c.sidebar_bg, t.c.app_bg, 0.88);
    out.c.chat_header_bg = mix(t.c.chat_header_bg, out.c.app_bg, 0.88);
    // The right sidebar's tab bar repeats the 88% sidebar fill over the
    // already-composited sidebar.
    out.sidebar_tab_bar_bg = mix(t.c.sidebar_bg, out.c.sidebar_bg, 0.88);
    out
}

/// UI font size bounds.
pub const UI_FONT_SIZE_MIN: f32 = 10.0;
pub const UI_FONT_SIZE_MAX: f32 = 20.0;
pub const UI_FONT_SIZE_DEFAULT: f32 = 13.0;

pub fn clamp_ui_font_size(size: f32) -> f32 {
    size.clamp(UI_FONT_SIZE_MIN, UI_FONT_SIZE_MAX)
}

/// The persisted appearance preferences.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    pub mode: ThemeMode,
    pub dark_id: String,
    pub light_id: String,
    pub ui_font_size: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            mode: ThemeMode::Dark,
            dark_id: DEFAULT_DARK.to_string(),
            light_id: DEFAULT_LIGHT.to_string(),
            ui_font_size: UI_FONT_SIZE_DEFAULT,
        }
    }
}

impl Appearance {
    /// Build from the raw `app_settings` values:
    /// `theme_dark ?? theme ?? default-dark`, `theme_light ?? default-light`.
    /// Ids are kept as stored until [`Appearance::resolve`] checks them
    /// against the loaded themes (user themes load after hydration).
    pub fn from_settings(
        mode: Option<&str>,
        dark: Option<&str>,
        light: Option<&str>,
        legacy: Option<&str>,
        ui_font_size: Option<&str>,
    ) -> Self {
        Self {
            mode: mode.map(ThemeMode::parse).unwrap_or_default(),
            dark_id: dark.or(legacy).unwrap_or(DEFAULT_DARK).to_string(),
            light_id: light.unwrap_or(DEFAULT_LIGHT).to_string(),
            ui_font_size: ui_font_size
                .and_then(|s| s.trim().parse::<f32>().ok())
                .map(clamp_ui_font_size)
                .unwrap_or(UI_FONT_SIZE_DEFAULT),
        }
    }

    /// An id no theme answers to (a removed user theme, a typo)
    /// falls back to the default for its slot.
    pub fn resolve(&mut self, themes: &ThemeRegistry) {
        if !themes.knows(&self.dark_id) {
            self.dark_id = DEFAULT_DARK.to_string();
        }
        if !themes.knows(&self.light_id) {
            self.light_id = DEFAULT_LIGHT.to_string();
        }
    }

    pub fn dark_slot(&self, system_dark: bool) -> bool {
        match self.mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => system_dark,
        }
    }

    /// The theme id that applies given the OS preference.
    pub fn effective_id(&self, system_dark: bool) -> &str {
        if self.dark_slot(system_dark) {
            &self.dark_id
        } else {
            &self.light_id
        }
    }

    /// `ui_font_size / 13` — the UI zoom factor.
    pub fn zoom(&self) -> f32 {
        self.ui_font_size / UI_FONT_SIZE_DEFAULT
    }
}

/// One entry in the theme picker: built-ins in `BUILTIN_THEMES` order, then
/// user themes.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeChoice {
    pub id: String,
    pub name: String,
    pub dark: bool,
    pub user: bool,
    pub description: Option<String>,
    pub author: Option<String>,
}

/// All built-in themes, resolved once from the embedded stylesheet, plus
/// the user themes from `~/.claudette/themes/` once they load.
pub struct ThemeRegistry {
    themes: Vec<Arc<ThemeTokens>>,
    user: Vec<user::UserTheme>,
}

impl ThemeRegistry {
    pub fn load() -> Self {
        let sheet = css::Stylesheet::embedded();
        let themes = BUILTIN_THEMES
            .iter()
            .map(|m| Arc::new(ThemeTokens::from_vars(m.id, &sheet.cascade(m.id))))
            .collect();
        Self {
            themes,
            user: Vec::new(),
        }
    }

    /// Replace the user themes. A user theme whose id matches a built-in
    /// overrides it.
    pub fn set_user_themes(&mut self, user: Vec<user::UserTheme>) {
        let sheet = css::Stylesheet::embedded();
        self.themes.truncate(BUILTIN_THEMES.len());
        for u in &user {
            let tokens = Arc::new(ThemeTokens::from_vars(
                &u.id,
                &sheet.cascade_user(u.is_light(), &u.colors),
            ));
            match self.themes.iter().position(|t| t.id == u.id) {
                Some(i) => self.themes[i] = tokens,
                None => self.themes.push(tokens),
            }
        }
        self.user = user;
    }

    pub fn get(&self, id: &str) -> Arc<ThemeTokens> {
        self.themes
            .iter()
            .rev()
            .find(|t| t.id == id)
            .or_else(|| self.themes.first())
            .cloned()
            .expect("theme registry is never empty")
    }

    /// Is `id` a theme the registry can show (built-in or loaded user theme)?
    pub fn knows(&self, id: &str) -> bool {
        self.themes.iter().any(|t| t.id == id)
    }

    /// The picker list: built-ins, then user themes in file order.
    pub fn choices(&self) -> Vec<ThemeChoice> {
        let mut out: Vec<ThemeChoice> = BUILTIN_THEMES
            .iter()
            .map(|m| ThemeChoice {
                id: m.id.to_string(),
                name: m.name.to_string(),
                dark: m.dark,
                user: false,
                description: Some(m.description.into()),
                author: None,
            })
            .collect();
        for u in &self.user {
            let choice = ThemeChoice {
                id: u.id.clone(),
                name: u.name.clone(),
                dark: !u.is_light(),
                user: true,
                description: u.description.clone(),
                author: u.author.clone(),
            };
            match out.iter().position(|c| c.id == u.id) {
                Some(i) => out[i] = choice,
                None => out.push(choice),
            }
        }
        out
    }

    #[cfg(test)]
    pub fn all(&self) -> &[Arc<ThemeTokens>] {
        &self.themes
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mac_composite_matches_brink_capture() {
        let t = super::ThemeRegistry::load().get("brink");
        let m = super::mac_composited(&t);
        // The original (74,66,66) and (43,37,37) samples are display
        // values. These are the exact same pixels converted to sRGB
        // with the capture's embedded Color LCD profile.
        assert_eq!(m.c.sidebar_bg, egui::Color32::from_rgb(76, 66, 66));
        assert_eq!(m.c.app_bg, egui::Color32::from_rgb(44, 37, 37));
        let h = m.c.chat_header_bg;
        assert!(
            (h.r() as i32 - 38).abs() <= 2 && (h.b() as i32 - 55).abs() <= 2,
            "{h:?}"
        );
    }

    #[test]
    fn mac_panels_composite_over_each_themes_opaque_root() {
        let themes = ThemeRegistry::load();
        for t in themes.all() {
            let rendered = mac_composited(t);
            assert_eq!(rendered.c.app_bg, t.c.app_bg);
            assert_eq!(rendered.c.accent_primary, t.c.accent_primary);
            assert_eq!(rendered.c.sidebar_bg, mix(t.c.sidebar_bg, t.c.app_bg, 0.88));
            assert_eq!(
                rendered.c.chat_header_bg,
                mix(t.c.chat_header_bg, t.c.app_bg, 0.88)
            );
        }
        let hc = mac_composited(&themes.get("high-contrast"));
        assert_eq!(hc.c.app_bg, Color32::from_rgb(4, 4, 8));
        assert_eq!(hc.c.sidebar_bg, Color32::from_rgb(9, 9, 13));
    }

    use super::*;

    #[test]
    fn registry_resolves_all_builtins_without_magenta() {
        let reg = ThemeRegistry::load();
        assert_eq!(reg.all().len(), 14);
        for t in reg.all() {
            for (name, c) in t.c.entries() {
                assert_ne!(c, egui::Color32::MAGENTA, "{}: --{name} unresolved", t.id);
            }
            let meta = theme_meta(&t.id).unwrap();
            assert_eq!(t.dark, meta.dark, "{} color-scheme mismatch", t.id);
        }
    }

    #[test]
    fn default_dark_signature_colors() {
        let t = ThemeRegistry::load().get(DEFAULT_DARK);
        assert_eq!(t.c.app_bg, egui::Color32::from_rgb(0x1c, 0x18, 0x15));
        assert_eq!(
            t.c.accent_primary,
            egui::Color32::from_rgb(0xe0, 0x78, 0x50)
        );
        assert_eq!(t.c.tool_bash, egui::Color32::from_rgb(0x7e, 0xe0, 0x7e));
        assert_eq!(t.layout.workspace_header_h, 54.0);
        assert_eq!(t.radii.md, 6.0);
        assert_eq!(t.shadow_md.blur, 12.0);
    }

    #[test]
    fn user_themes_join_the_registry_and_picker() {
        let mut reg = ThemeRegistry::load();
        assert!(!reg.knows("ocean"));
        let ocean = user::parse_theme_file(
            r##"{"id":"ocean","name":"Ocean","colors":{"color-scheme":"dark","app-bg":"#102030","sidebar-bg":"#203040","text-primary":"#f0f0f0","accent-primary":"#ff8800"}}"##,
            "ocean",
        )
        .unwrap();
        reg.set_user_themes(vec![ocean]);
        assert!(reg.knows("ocean"));
        let t = reg.get("ocean");
        assert_eq!(t.c.app_bg, egui::Color32::from_rgb(0x10, 0x20, 0x30));
        assert_eq!(
            t.c.accent_primary,
            egui::Color32::from_rgb(0xff, 0x88, 0x00)
        );
        assert!(t.dark);
        // `:root[data-user-theme]` re-derives surface-raised from the user's
        // sidebar and text colours (95% sidebar-bg).
        let raised = t.c.surface_raised;
        assert!(raised.r() > 0x20 && raised.r() < 0x40, "{raised:?}");
        let choices = reg.choices();
        assert_eq!(choices.len(), BUILTIN_THEMES.len() + 1);
        assert_eq!(choices.last().unwrap().name, "Ocean");
        assert!(choices.last().unwrap().user);
        // Unknown ids still fall back to the first built-in.
        assert_eq!(reg.get("missing").id, DEFAULT_DARK);
    }

    #[test]
    fn appearance_falls_back_like_app_tsx() {
        let reg = ThemeRegistry::load();
        let mut a = Appearance::from_settings(
            Some("bogus"),
            Some("nope"),
            None,
            Some("jellybeans"),
            Some("40"),
        );
        a.resolve(&reg);
        assert_eq!(a.mode, ThemeMode::Dark);
        // `theme_dark ?? theme`: a stored (if unknown) dark id wins over the
        // legacy key, then resolves to the default.
        assert_eq!(a.dark_id, DEFAULT_DARK);
        let mut legacy = Appearance::from_settings(None, None, None, Some("jellybeans"), None);
        legacy.resolve(&reg);
        assert_eq!(legacy.dark_id, "jellybeans");
        assert_eq!(a.light_id, DEFAULT_LIGHT);
        assert_eq!(a.ui_font_size, UI_FONT_SIZE_MAX);
        let s = Appearance {
            mode: ThemeMode::System,
            ..Appearance::default()
        };
        assert_eq!(s.effective_id(false), DEFAULT_LIGHT);
        assert_eq!(s.effective_id(true), DEFAULT_DARK);
    }
}
