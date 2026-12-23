//! The application views: sidebars, center router, overlays.

pub mod agents_panel;
pub mod background_banner;
pub mod chat;
pub mod checkpoint_view;
pub mod dashboard;
pub mod devtools;
pub mod diff_model;
pub mod diff_viewer;
pub mod documents;
mod explorer;
pub mod factory;
mod file_badges;
pub mod file_viewer;
pub mod guard_dialogs;
pub mod metrics_modal;
pub mod missing_cli;
pub mod new_workspace;
pub mod palette;
pub mod pr_banner;
pub mod project;
pub mod remote;
pub mod repo_dialogs;
pub mod review;
pub mod right_sidebar;
pub mod scheduler;
pub mod scm_view;
pub mod settings;
pub mod shortcuts_modal;
pub mod sidebar;
pub mod sidebar_menu;
pub mod untrusted;
pub mod update_banner;
pub mod usage;
pub mod workspace_dialogs;
pub(crate) mod workspace_meta;

use std::path::Path;

use egui::{Frame, Id, Margin, Response, Stroke, TextEdit, Ui};

use crate::theme::fonts::{Type, Weight, sans};
use crate::theme::{Appearance, ThemeRegistry, ThemeTokens};
use crate::ui::panel_header::Chrome;
use crate::ui::primitives::{radius, text};

/// Read-only context every view gets.
pub struct Cx<'a> {
    pub t: &'a ThemeTokens,
    pub chrome: Chrome,
    pub themes: &'a ThemeRegistry,
    pub appearance: &'a Appearance,
    pub db_path: &'a Path,
    pub version: &'static str,
}

/// Single-line input: `--chat-input-bg`, 1px `--border-subtle` (focus ring
/// colour when focused), radius 4, 6×8 padding.
pub fn text_input(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut String,
    hint: &str,
    id: Id,
    width: f32,
) -> Response {
    let focused = ui.memory(|m| m.has_focus(id));
    let border = if focused {
        t.c.focus_ring
    } else {
        t.c.border_subtle
    };
    Frame::NONE
        .fill(t.c.chat_input_bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(radius(t.radii.sm))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.add(
                TextEdit::singleline(value)
                    .id(id)
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .desired_width(width - 18.0)
                    .font(sans(Type::Body.size(), Weight::Regular))
                    .text_color(t.c.text_primary)
                    .hint_text(text(hint, Type::Body, t.c.text_dim)),
            )
        })
        .inner
}

/// Section caption used inside sidebars ("Workspaces", "Archived").
pub fn caption(ui: &mut Ui, t: &ThemeTokens, s: &str) -> Response {
    crate::ui::primitives::label(ui, text(s, Type::Caption, t.c.text_muted))
}

/// Paint a centred empty-state line.
pub fn empty_state(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        ui.add(egui::Label::new(text(s, Type::Body, t.c.text_dim)).wrap());
    });
}
