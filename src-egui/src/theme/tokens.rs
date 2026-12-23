//! Typed design tokens for one resolved theme.

use egui::Color32;

use super::css::{Rgba, ThemeVars};

/// A drop shadow layer (`--shadow-*`): vertical offset, blur, colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowToken {
    pub offset_y: f32,
    pub blur: f32,
    pub color: Color32,
}

impl ShadowToken {
    pub fn to_egui(self) -> egui::Shadow {
        egui::Shadow {
            offset: [0, self.offset_y.round() as i8],
            blur: self.blur.round().clamp(0.0, 255.0) as u8,
            spread: 0,
            color: self.color,
        }
    }
}

macro_rules! color_tokens {
    ($($field:ident => $css:literal),* $(,)?) => {
        /// Every semantic colour the egui shell paints with, resolved from
        /// `theme.css` for one theme.
        #[derive(Debug, Clone, PartialEq)]
        pub struct Colors {
            $(pub $field: Color32,)*
        }

        impl Colors {
            fn from_vars(vars: &ThemeVars) -> Self {
                Self {
                    $($field: vars
                        .color($css)
                        .map(Rgba::to_color32)
                        .unwrap_or(Color32::MAGENTA),)*
                }
            }

            /// `(css-name, colour)` for every typed token.
            #[cfg(test)]
            pub fn entries(&self) -> Vec<(&'static str, Color32)> {
                vec![$(($css, self.$field),)*]
            }
        }
    };
}

color_tokens! {
    // OpenPeon empty state
    purple_bg => "purple-bg",
    purple_bg_hover => "purple-bg-hover",
    purple_border => "purple-border",
    purple_border_hover => "purple-border-hover",
    purple_btn_bg => "purple-btn-bg",
    purple_btn_bg_hover => "purple-btn-bg-hover",
    purple_text => "purple-text",
    // Brand accent
    accent_primary => "accent-primary",
    accent_dim => "accent-dim",
    accent_bg => "accent-bg",
    accent_bg_strong => "accent-bg-strong",
    accent_text => "accent-text",
    on_accent => "on-accent",
    mascot_pink => "mascot-pink",
    // Surfaces / elevation
    app_bg => "app-bg",
    sidebar_bg => "sidebar-bg",
    sidebar_border => "sidebar-border",
    chat_input_bg => "chat-input-bg",
    chat_header_bg => "chat-header-bg",
    terminal_bg => "terminal-bg",
    surface_raised => "surface-raised",
    surface_overlay => "surface-overlay",
    border_subtle => "border-subtle",
    edge_highlight => "edge-highlight",
    // Text ramp
    text_primary => "text-primary",
    text_muted => "text-muted",
    text_dim => "text-dim",
    text_faint => "text-faint",
    text_separator => "text-separator",
    // Interactive
    hover_bg => "hover-bg",
    hover_bg_subtle => "hover-bg-subtle",
    selected_bg => "selected-bg",
    divider => "divider",
    focus_ring => "focus-ring",
    scrollbar_thumb => "scrollbar-thumb",
    scrollbar_thumb_hover => "scrollbar-thumb-hover",
    // Agent status + attention badges
    status_running => "status-running",
    status_idle => "status-idle",
    status_stopped => "status-stopped",
    badge_done => "badge-done",
    badge_plan => "badge-plan",
    badge_ask => "badge-ask",
    // Semantic families
    accent_success => "accent-success",
    accent_success_bg => "accent-success-bg",
    accent_success_border => "accent-success-border",
    accent_warning => "accent-warning",
    accent_warning_bg => "accent-warning-bg",
    accent_warning_border => "accent-warning-border",
    accent_error => "accent-error",
    accent_error_bg => "accent-error-bg",
    accent_error_border => "accent-error-border",
    accent_error_hover => "accent-error-hover",
    accent_info => "accent-info",
    accent_info_bg => "accent-info-bg",
    accent_info_border => "accent-info-border",
    accent_secondary => "accent-secondary",
    accent_tertiary => "accent-tertiary",
    // Document status marks
    doc_status_draft => "doc-status-draft",
    doc_status_in_review => "doc-status-in-review",
    doc_status_accepted => "doc-status-accepted",
    doc_status_superseded => "doc-status-superseded",
    // Syntax
    syntax_keyword => "syntax-keyword",
    syntax_string => "syntax-string",
    syntax_number => "syntax-number",
    syntax_comment => "syntax-comment",
    syntax_function => "syntax-function",
    syntax_type => "syntax-type",
    syntax_variable => "syntax-variable",
    syntax_operator => "syntax-operator",
    // Tool chips (brand-invariant)
    tool_read => "tool-read",
    tool_write => "tool-write",
    tool_edit => "tool-edit",
    tool_bash => "tool-bash",
    tool_web => "tool-web",
    tool_agent => "tool-agent",
    tool_task => "tool-task",
    // Data viz
    data_highlight => "data-highlight",
    data_base => "data-base",
    data_track => "data-track",
    // Diff
    diff_added_bg => "diff-added-bg",
    diff_removed_bg => "diff-removed-bg",
    diff_added_text => "diff-added-text",
    diff_removed_text => "diff-removed-text",
    diff_hunk_header => "diff-hunk-header",
    diff_line_number => "diff-line-number",
    git_gutter_modified => "git-gutter-modified",
    // Chat surfaces
    chat_user_bg => "chat-user-bg",
    chat_system_bg => "chat-system-bg",
    toolbar_active => "toolbar-active",
    toolbar_active_text => "toolbar-active-text",
    // Errors / overlays
    error_bg => "error-bg",
    error_border => "error-border",
    overlay_bg => "overlay-bg",
    overlay_bg_heavy => "overlay-bg-heavy",
    // Terminal
    terminal_fg => "terminal-fg",
    terminal_cursor => "terminal-cursor",
    terminal_selection => "terminal-selection",
    terminal_search_match_bg => "terminal-search-match-bg",
    terminal_search_active_match_bg => "terminal-search-active-match-bg",
    // Category slots
    category_a_fg => "category-a-fg",
    category_b_fg => "category-b-fg",
    category_c_fg => "category-c-fg",
    category_d_fg => "category-d-fg",
    category_e_fg => "category-e-fg",
    category_f_fg => "category-f-fg",
    category_g_fg => "category-g-fg",
    category_h_fg => "category-h-fg",
}

/// Corner radii (`--radius-*`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub pill: f32,
}

/// Layout geometry tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// `--workspace-header-h` (54px): center panel header + right tab bar.
    pub workspace_header_h: f32,
    /// `--tab-bar-h` (39px): chat session tab strip.
    pub tab_bar_h: f32,
    /// `--sidebar-width` (260px).
    pub sidebar_width: f32,
    /// Right sidebar default (`--right-sidebar-w`).
    pub right_sidebar_width: f32,
    /// `--title-bar-toggle-left` (86px): macOS pinned sidebar toggle.
    pub title_bar_toggle_left: f32,
    /// `--title-bar-toggle-size` (26px).
    pub title_bar_toggle_size: f32,
    /// `--scrollbar-size` (8px).
    pub scrollbar_size: f32,
}

/// A fully-resolved built-in theme.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeTokens {
    pub id: String,
    pub dark: bool,
    pub c: Colors,
    pub radii: Radii,
    pub layout: Layout,
    pub shadow_sm: ShadowToken,
    pub shadow_md: ShadowToken,
    pub shadow_lg: ShadowToken,
    /// Right-sidebar tab bar fill: `--sidebar-bg`, except on macOS where it
    /// composites twice (see `theme::mac_composited`).
    pub sidebar_tab_bar_bg: Color32,
}

pub(crate) fn luminance(color: Color32) -> f32 {
    let rgba = egui::Rgba::from(color);
    0.2126 * rgba.r() + 0.7152 * rgba.g() + 0.0722 * rgba.b()
}

pub(crate) fn readable_on_light(color: Color32, background: f32) -> Color32 {
    let max_luminance = (background + 0.05) / 5.5 - 0.05;
    let actual = luminance(color);
    if actual <= max_luminance || max_luminance <= 0.0 {
        return color;
    }
    let scale = max_luminance / actual;
    let source = egui::Rgba::from(color);
    egui::Rgba::from_rgb(source.r() * scale, source.g() * scale, source.b() * scale).into()
}

impl ThemeTokens {
    pub fn from_vars(id: &str, vars: &ThemeVars) -> Self {
        let px = |name: &str, default: f32| vars.px(name).unwrap_or(default);
        let shadow = |name: &str| {
            vars.shadow(name)
                .map(|(y, blur, c)| ShadowToken {
                    offset_y: y,
                    blur,
                    color: c.to_color32(),
                })
                .unwrap_or(ShadowToken {
                    offset_y: 0.0,
                    blur: 0.0,
                    color: Color32::TRANSPARENT,
                })
        };
        let mut c = Colors::from_vars(vars);
        if vars.raw("color-scheme") == Some("light") {
            // The stylesheet inherits light violet text from the dark theme.
            let bg = c
                .app_bg
                .blend(c.purple_bg_hover)
                .blend(c.purple_btn_bg_hover);
            c.purple_text = readable_on_light(c.purple_text, luminance(bg));
        }
        Self {
            sidebar_tab_bar_bg: c.sidebar_bg,
            id: id.to_string(),
            dark: vars.raw("color-scheme") != Some("light"),
            c,
            radii: Radii {
                xs: px("radius-xs", 3.0),
                sm: px("radius-sm", 4.0),
                md: px("radius-md", 6.0),
                lg: px("radius-lg", 8.0),
                xl: px("radius-xl", 12.0),
                pill: 999.0,
            },
            layout: Layout {
                workspace_header_h: px("workspace-header-h", 54.0),
                tab_bar_h: px("tab-bar-h", 39.0),
                sidebar_width: px("sidebar-width", 260.0),
                right_sidebar_width: 250.0,
                title_bar_toggle_left: px("title-bar-toggle-left", 86.0),
                title_bar_toggle_size: px("title-bar-toggle-size", 26.0),
                scrollbar_size: px("scrollbar-size", 8.0),
            },
            shadow_sm: shadow("shadow-sm"),
            shadow_md: shadow("shadow-md"),
            shadow_lg: shadow("shadow-lg"),
        }
    }
}

#[cfg(test)]
mod syntax_parity_tests {
    use super::*;

    fn hex(rgb: u32) -> Color32 {
        Color32::from_rgb(
            ((rgb >> 16) & 0xff) as u8,
            ((rgb >> 8) & 0xff) as u8,
            (rgb & 0xff) as u8,
        )
    }

    #[test]
    fn every_builtin_theme_matches_exact_css_syntax_colors() {
        let reg = crate::theme::ThemeRegistry::load();
        // (id, keyword, string, number, comment, function, type, variable, operator)
        let expected: [(&str, [u32; 8]); 14] = [
            (
                "default-dark",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0x686058, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
            (
                "default-light",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0xb8afa5, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
            (
                "brink",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0x907e80, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
            (
                "high-contrast",
                [
                    0xd090ff, 0x44ff44, 0xffaa00, 0x888899, 0x66bbff, 0xffdd00, 0xff4444, 0x00ffdd,
                ],
            ),
            (
                "jellybeans",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0x686160, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
            (
                "jellybeans-muted",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0x656161, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
            (
                "midnight-blue",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0x535f7c, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
            (
                "rose-pine",
                [
                    0xc4a7e7, 0xf6c177, 0xebbcba, 0x6e6a86, 0x9ccfd8, 0x9ccfd8, 0xe0def4, 0x908caa,
                ],
            ),
            (
                "rose-pine-dawn",
                [
                    0x907aa9, 0xea9d34, 0xd7827e, 0x9893a5, 0x56949f, 0x56949f, 0x575279, 0x797593,
                ],
            ),
            (
                "rose-pine-moon",
                [
                    0xc4a7e7, 0xf6c177, 0xea9a97, 0x6e6a86, 0x9ccfd8, 0x9ccfd8, 0xe0def4, 0x908caa,
                ],
            ),
            (
                "sidekick",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0x686580, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
            (
                "solarized-dark",
                [
                    0x859900, 0x2aa198, 0xd33682, 0x586e75, 0x268bd2, 0xb58900, 0xcb4b16, 0x859900,
                ],
            ),
            (
                "solarized-light",
                [
                    0x859900, 0x2aa198, 0xd33682, 0x93a1a1, 0x268bd2, 0xb58900, 0xcb4b16, 0x859900,
                ],
            ),
            (
                "warm-ember",
                [
                    0xc0a0f0, 0x6ccc80, 0xf0a050, 0x695e51, 0x8cb8e0, 0xe0c050, 0xf07070, 0x6cb6ff,
                ],
            ),
        ];
        assert_eq!(expected.len(), crate::theme::BUILTIN_THEMES.len());
        for (id, want) in expected {
            let t = reg.get(id);
            let got = [
                t.c.syntax_keyword,
                t.c.syntax_string,
                t.c.syntax_number,
                t.c.syntax_comment,
                t.c.syntax_function,
                t.c.syntax_type,
                t.c.syntax_variable,
                t.c.syntax_operator,
            ];
            let want = want.map(hex);
            assert_eq!(got, want, "syntax color mismatch for theme {id}");
        }
    }
}
